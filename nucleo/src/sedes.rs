//! 4b: enlazar sedes por VPN (README, «Enlazar sedes por VPN»). Unir el Crewdeck de casa (la **central**) con otro en
//! otro lugar (una **sede**: el trabajo, la casa de un familiar) para ver lo que se elija de su red como si estuviera en casa.
//!
//! Cómo funciona:
//! - La central ya tiene la VPN de X3 encendida (`crewdeck0`, un puerto UDP abierto). Crea una **invitación** (texto o QR,
//!   caduca en 24 h, de un solo uso) con su dirección, su clave pública, la IP de la sede en la VPN, una clave privada nueva
//!   para la sede (no se guarda en la central) y un secreto. La sede la pega en su Crewdeck: levanta `crewsede0` hacia la
//!   central y, por el túnel, se presenta con el secreto (`POST /api/sedes/latido`) diciendo cuál es su red local.
//! - **Redes que se pisan**: si la red de la sede choca con algo de la central (las dos en 192.168.0.x), la central le da
//!   una red propia (10.1xx.0.0 con el mismo tamaño) y la sede traduce con NETMAP; lo mismo al revés para lo que la central
//!   deje ver de casa (10.99.0.0).
//! - **Nada abierto por defecto**: cada lado elige qué equipos (y puertos) de **su** red ve el otro, y lo aplica su propio
//!   cortafuegos (cadena `CREWDECK-SEDES` en la central, `CREWDECK-SEDE` en la sede). La sede solo llega por su cuenta al
//!   panel de la central (para el latido). Todo lo que sale de la sede hacia la central va enmascarado con su IP del túnel.
//! - **Latido** cada minuto de la sede a la central: mantiene al día lo visible de cada lado. Sin latido en 3 minutos,
//!   aviso en Monitoreo y por Telegram en los dos lados, y la sede reinicia su túnel (vuelve a resolver la dirección).
//!
//! Límites: al menos una sede necesita un puerto UDP abierto (la central). Desde los demás equipos de la red de casa se
//! llega a la sede solo si el router sabe la ruta; desde el servidor y desde los dispositivos de la VPN, siempre.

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

const IFACE: &str = "crewsede0";
const CONF: &str = "/etc/wireguard/crewsede0.conf";
const REGLAS: &str = "/etc/wireguard/crewsede0.reglas";
const CLAVE: &str = "/etc/crewdeck/sede/clave";
const SYSCTL: &str = "/etc/sysctl.d/99-crewdeck-sede.conf";
const PREFIJO: &str = "crewdeck-sede1:";
const CADUCA_SEG: i64 = 24 * 3600;
const SIN_LATIDO_SEG: i64 = 180;
const MAX_SEDES: usize = 20;
const MAX_VISIBLES: usize = 50;
/// Red con la que la central se deja ver cuando la suya choca con la de la sede.
const VISTA_CENTRAL: [u8; 2] = [10, 99];

// =====================================================================
// Redes (las usan el núcleo y el ayudante)
// =====================================================================

fn ipv4(s: &str) -> Option<u32> {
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
    Some(u32::from_be_bytes(o))
}

fn texto_ip(n: u32) -> String {
    std::net::Ipv4Addr::from(n).to_string()
}

fn privada(n: u32) -> bool {
    let o = n.to_be_bytes();
    o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168)
}

fn mascara(p: u32) -> u32 {
    if p == 0 { 0 } else { u32::MAX << (32 - p) }
}

/// Red privada «a.b.c.d/n» bien alineada, de /16 a /30: (base, prefijo).
pub(crate) fn red_valida(s: &str) -> Option<(u32, u32)> {
    let (ip, p) = s.split_once('/')?;
    let base = ipv4(ip)?;
    let p: u32 = p.parse().ok().filter(|p| (16..=30).contains(p))?;
    (privada(base) && base & !mascara(p) == 0).then_some((base, p))
}

fn texto_red(r: (u32, u32)) -> String {
    format!("{}/{}", texto_ip(r.0), r.1)
}

fn dentro(ip: u32, r: (u32, u32)) -> bool {
    ip & mascara(r.1) == r.0
}

fn se_pisan(a: (u32, u32), b: (u32, u32)) -> bool {
    let m = mascara(a.1.min(b.1));
    a.0 & m == b.0 & m
}

/// Traduce una IP de la red `de` a la misma posición en la red `a` (NETMAP).
fn traducir(ip: u32, de: (u32, u32), a: (u32, u32)) -> u32 {
    a.0 | (ip & !mascara(de.1))
}

/// Lo que un lado deja ver al otro: equipos de su red, con un puerto TCP o enteros.
#[derive(Clone, Debug, PartialEq)]
struct Visible {
    ip: u32,
    puerto: Option<u16>,
    nombre: String,
}

fn leer_visibles(v: &Value, red: Option<(u32, u32)>) -> Result<Vec<Visible>, String> {
    let a = match v {
        Value::Null => return Ok(vec![]),
        Value::Array(a) => a,
        _ => return Err("Lista de equipos visibles no válida".into()),
    };
    if a.len() > MAX_VISIBLES {
        return Err("Demasiados equipos visibles".into());
    }
    let mut r = vec![];
    for x in a {
        let ip = x["ip"].as_str().and_then(ipv4).ok_or("IP no válida en la lista de visibles")?;
        if !privada(ip) || red.is_some_and(|n| !dentro(ip, n)) {
            return Err(format!("{} no está en la red de este lado", texto_ip(ip)));
        }
        let puerto = match &x["puerto"] {
            Value::Null => None,
            p => Some(p.as_u64().filter(|p| (1..=65535).contains(p)).ok_or("Puerto no válido")? as u16),
        };
        let nombre: String = x["nombre"].as_str().unwrap_or("").trim().chars().filter(|c| !c.is_control()).take(40).collect();
        if !r.iter().any(|y: &Visible| y.ip == ip && y.puerto == puerto) {
            r.push(Visible { ip, puerto, nombre });
        }
    }
    Ok(r)
}

fn json_visibles(v: &[Visible], de: Option<((u32, u32), (u32, u32))>) -> Value {
    json!(v
        .iter()
        .map(|x| json!({ "ip": texto_ip(de.map_or(x.ip, |(r, a)| traducir(x.ip, r, a))), "puerto": x.puerto, "nombre": x.nombre }))
        .collect::<Vec<_>>())
}

/// Reglas de iptables (formato de `iptables-restore -n`) que permiten solo lo visible.
fn reglas_permitir(cadena: &str, origen: Option<&str>, visibles: &[Visible], fin: &str) -> String {
    let s = origen.map(|o| format!("-s {o} ")).unwrap_or_default();
    let mut t = String::new();
    for v in visibles {
        let p = v.puerto.map(|p| format!(" -p tcp --dport {p}")).unwrap_or_default();
        t.push_str(&format!("-A {cadena} {s}-d {}/32{p} -j {fin}\n", texto_ip(v.ip)));
    }
    t
}

// =====================================================================
// Central: reglas que escribe el ayudante junto con la VPN (vpn.rs)
// =====================================================================

/// Una sede tal como se la pasa el núcleo al ayudante dentro de los pares de la VPN.
pub(crate) struct SedeCentral {
    ip: u32,
    red: Option<(u32, u32)>,
    visibles: Vec<Visible>,
    vista_central: Option<((u32, u32), (u32, u32))>,
}

/// Valida la parte de sede de un par de la VPN (`{"red", "visibles", "vista", "real"}`) en el ayudante.
pub(crate) fn leer_sede_central(ip: &str, s: &Value) -> Result<SedeCentral, String> {
    let ip = ipv4(ip).ok_or("IP de sede no válida")?;
    let red = match s["red"].as_str() {
        Some(r) => Some(red_valida(r).ok_or("Red de sede no válida")?),
        None => None,
    };
    let vista_central = match (s["vista"].as_str(), s["real"].as_str()) {
        (Some(v), Some(r)) => {
            let (v, r) = (red_valida(v).ok_or("Red no válida")?, red_valida(r).ok_or("Red no válida")?);
            if v.1 != r.1 {
                return Err("Las dos redes de la traducción deben tener el mismo tamaño".into());
            }
            Some((v, r))
        }
        _ => None,
    };
    let visibles = leer_visibles(&s["visibles"], None)?;
    Ok(SedeCentral { ip, red, visibles, vista_central })
}

pub(crate) fn red_de(s: &SedeCentral) -> Option<String> {
    s.red.map(texto_red)
}

/// Cadenas `CREWDECK-SEDES` (filter, desde INPUT y FORWARD de crewdeck0) y `CREWDECK-SEDES-PRE` (nat, NETMAP).
pub(crate) fn reglas_central(sedes: &[SedeCentral], central: &str, panel: u16) -> String {
    let mut f = String::from("*filter\n:CREWDECK-SEDES - [0:0]\n-A CREWDECK-SEDES -m conntrack --ctstate RELATED,ESTABLISHED -j RETURN\n");
    let mut n = String::from("*nat\n:CREWDECK-SEDES-PRE - [0:0]\n");
    for s in sedes {
        let o = format!("{}/32", texto_ip(s.ip));
        f.push_str(&format!("-A CREWDECK-SEDES -s {o} -d {central}/32 -p tcp --dport {panel} -j RETURN\n-A CREWDECK-SEDES -s {o} -d {central}/32 -p icmp -j RETURN\n"));
        f.push_str(&reglas_permitir("CREWDECK-SEDES", Some(&o), &s.visibles, "RETURN"));
        f.push_str(&format!("-A CREWDECK-SEDES -s {o} -j DROP\n"));
        if let Some(r) = s.red {
            f.push_str(&format!("-A CREWDECK-SEDES -s {} -j DROP\n", texto_red(r)));
        }
        if let Some((v, r)) = s.vista_central {
            n.push_str(&format!("-A CREWDECK-SEDES-PRE -s {o} -d {} -j NETMAP --to {}\n", texto_red(v), texto_red(r)));
        }
    }
    format!("{f}COMMIT\n{n}COMMIT\n")
}

// =====================================================================
// Sede: ayudante (root)
// =====================================================================

fn escribir_600(f: &Ruta, texto: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = f.with_extension("tmp");
    let mut a = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).map_err(|e| e.to_string())?;
    a.write_all(texto.as_bytes()).map_err(|e| e.to_string())?;
    drop(a);
    std::fs::rename(&tmp, f).map_err(|e| e.to_string())
}

fn hay(prog: &str) -> bool {
    ["/usr/sbin/", "/usr/bin/", "/sbin/", "/bin/"].iter().any(|d| Ruta::new(&format!("{d}{prog}")).exists())
}

fn unidad() -> String {
    format!("wg-quick@{IFACE}")
}

/// Lo que manda el núcleo de la sede, validado por el ayudante.
struct EnlaceSede {
    endpoint: String,
    puerto: u16,
    publica_central: String,
    ip: u32,
    subred: (u32, u32),
    red_lan: (u32, u32),
    red_vista: (u32, u32),
    /// IPs (ya traducidas) de la central que esta sede puede ver.
    central: Vec<u32>,
    visibles: Vec<Visible>,
}

fn leer_enlace(a: &Value) -> Result<EnlaceSede, String> {
    let endpoint = a["endpoint"].as_str().unwrap_or("").to_string();
    if !crate::vpn::endpoint_valido(&endpoint) {
        return Err("Dirección de la central no válida".into());
    }
    let puerto = a["puerto"].as_u64().filter(|p| (1024..=65535).contains(p)).ok_or("Puerto no válido")? as u16;
    let publica_central = a["publica_central"].as_str().unwrap_or("").to_string();
    if !crate::vpn::clave_valida(&publica_central) {
        return Err("Clave de la central no válida".into());
    }
    let s = crate::vpn::subred_valida(a["subred"].as_str().unwrap_or("")).ok_or("Subred de la VPN no válida")?;
    let subred = (u32::from_be_bytes([s[0], s[1], s[2], 0]), 24);
    let ip = a["ip"].as_str().and_then(ipv4).filter(|ip| dentro(*ip, subred) && (2..=254).contains(&(ip & 255))).ok_or("IP de la sede no válida")?;
    let red_lan = red_valida(a["red_lan"].as_str().unwrap_or("")).ok_or("Red local no válida (de /16 a /30)")?;
    let red_vista = match a["red_vista"].as_str() {
        Some(r) => red_valida(r).filter(|r| r.1 == red_lan.1).ok_or("Red traducida no válida")?,
        None => red_lan,
    };
    if se_pisan(subred, red_lan) {
        return Err("La red local de la sede choca con la subred de la VPN de la central".into());
    }
    let mut central = vec![];
    for x in a["central"].as_array().cloned().unwrap_or_default() {
        let ip = x.as_str().and_then(ipv4).filter(|i| privada(*i)).ok_or("IP de la central no válida")?;
        if dentro(ip, red_lan) {
            return Err("Una IP de la central choca con la red local".into());
        }
        if !central.contains(&ip) {
            central.push(ip);
        }
    }
    if central.len() > MAX_VISIBLES {
        return Err("Demasiados equipos de la central".into());
    }
    let visibles = leer_visibles(&a["visibles"], Some(red_lan))?;
    Ok(EnlaceSede { endpoint, puerto, publica_central, ip, subred, red_lan, red_vista, central, visibles })
}

fn lan_iface() -> Result<String, String> {
    let (dev, _, _) = crate::vpn::redes_de_casa();
    dev.filter(|d| (1..=15).contains(&d.len()) && d.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))).ok_or_else(|| "No se encontró la interfaz de la red local".into())
}

fn escribir_sede(x: &EnlaceSede, privada: &str) -> Result<(), String> {
    let lan = lan_iface()?;
    let ip = texto_ip(x.ip);
    // Reglas: lo que la central puede ver de aquí, y el enmascarado en los dos sentidos.
    let mut f = String::from("*filter\n:CREWDECK-SEDE - [0:0]\n-A CREWDECK-SEDE -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT\n");
    f.push_str(&format!("-A CREWDECK-SEDE -d {ip}/32 -p icmp -j ACCEPT\n"));
    f.push_str(&reglas_permitir("CREWDECK-SEDE", None, &x.visibles, "ACCEPT"));
    f.push_str("-A CREWDECK-SEDE -j DROP\nCOMMIT\n*nat\n:CREWDECK-SEDE-PRE - [0:0]\n:CREWDECK-SEDE-POST - [0:0]\n");
    if x.red_vista != x.red_lan {
        f.push_str(&format!("-A CREWDECK-SEDE-PRE -d {} -j NETMAP --to {}\n", texto_red(x.red_vista), texto_red(x.red_lan)));
    }
    f.push_str(&format!("-A CREWDECK-SEDE-POST -s {} -o {lan} -j MASQUERADE\n", texto_red(x.subred)));
    f.push_str(&format!("-A CREWDECK-SEDE-POST -o {IFACE} ! -s {ip}/32 -j MASQUERADE\nCOMMIT\n"));
    escribir_600(Ruta::new(REGLAS), &f)?;
    let up = format!(
        "iptables-restore -n {REGLAS}; iptables -I INPUT 1 -i %i -j CREWDECK-SEDE; iptables -I FORWARD 1 -i %i -j CREWDECK-SEDE; iptables -I FORWARD 1 -o %i -j ACCEPT; iptables -t nat -I PREROUTING 1 -i %i -j CREWDECK-SEDE-PRE; iptables -t nat -I POSTROUTING 1 -j CREWDECK-SEDE-POST"
    );
    let down = "iptables -D INPUT -i %i -j CREWDECK-SEDE; iptables -D FORWARD -i %i -j CREWDECK-SEDE; iptables -D FORWARD -o %i -j ACCEPT; iptables -t nat -D PREROUTING -i %i -j CREWDECK-SEDE-PRE; iptables -t nat -D POSTROUTING -j CREWDECK-SEDE-POST";
    let mut permitidas = vec![texto_red(x.subred)];
    permitidas.extend(x.central.iter().map(|i| format!("{}/32", texto_ip(*i))));
    let conf = format!(
        "# Lo escribe Crewdeck (Red > Sedes): no lo edites a mano, se reescribe.\n[Interface]\nAddress = {ip}/32\nPrivateKey = {privada}\nPostUp = {up}\nPostDown = {down}\n\n[Peer]\nPublicKey = {}\nEndpoint = {}:{}\nAllowedIPs = {}\nPersistentKeepalive = 25\n",
        x.publica_central,
        x.endpoint,
        x.puerto,
        permitidas.join(", ")
    );
    escribir_600(Ruta::new(CONF), &conf)?;
    escribir_600(Ruta::new(SYSCTL), "net.ipv4.ip_forward = 1\n")?;
    crate::ayudante::orden("sysctl", &["-q", "-w", "net.ipv4.ip_forward=1"], None)?;
    Ok(())
}

fn activa_sede() -> bool {
    crate::ayudante::orden("systemctl", &["is-active", "--quiet", &unidad()], None).is_ok()
}

pub fn atender_root(accion: &str, a: &Value) -> Result<Value, String> {
    match accion {
        "sede_unir" | "sede_reglas" => {
            if !(hay("wg") && hay("wg-quick") && hay("iptables") && hay("iptables-restore")) {
                return Err("Falta WireGuard o iptables en el equipo: instálalos con «sudo apt install wireguard-tools iptables»".into());
            }
            let x = leer_enlace(a)?;
            let privada = if accion == "sede_unir" {
                let k = a["privada"].as_str().unwrap_or("").to_string();
                if !crate::vpn::clave_valida(&k) {
                    return Err("Clave de la invitación no válida".into());
                }
                // La subred de la central no puede pisar otra red de este equipo (su propia VPN, Docker…).
                let rutas: Vec<Value> = crate::ayudante::orden("ip", &["-j", "-4", "route", "show"], None).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
                for d in rutas.iter().filter(|r| r["dev"].as_str() != Some(IFACE)).filter_map(|r| r["dst"].as_str()) {
                    let r = d.split_once('/').map_or((d, "32"), |(i, p)| (i, p));
                    if let (Some(i), Ok(p)) = (ipv4(r.0), r.1.parse::<u32>()) {
                        if p <= 32 && se_pisan((i & mascara(p), p), x.subred) {
                            return Err(format!("La subred de la VPN de la central ({}) choca con una red de este equipo ({d})", texto_red(x.subred)));
                        }
                    }
                }
                escribir_600(Ruta::new(CLAVE), &format!("{k}\n"))?;
                k
            } else {
                std::fs::read_to_string(CLAVE).map(|s| s.trim().to_string()).ok().filter(|k| crate::vpn::clave_valida(k)).ok_or("Esta sede no está enlazada")?
            };
            escribir_sede(&x, &privada)?;
            crate::ayudante::orden("systemctl", &["enable", "--quiet", &unidad()], None)?;
            crate::ayudante::orden("systemctl", &["restart", &unidad()], None)?;
            Ok(json!({ "activa": activa_sede() }))
        }
        "sede_estado" => {
            let mut saludo = 0i64;
            if activa_sede() {
                if let Ok(s) = crate::ayudante::orden("wg", &["show", IFACE, "latest-handshakes"], None) {
                    saludo = s.lines().filter_map(|l| l.split('\t').nth(1)).filter_map(|x| x.trim().parse().ok()).max().unwrap_or(0);
                }
            }
            Ok(json!({ "activa": activa_sede(), "saludo": saludo }))
        }
        "sede_reconectar" => {
            // Reiniciar el túnel vuelve a resolver la dirección de la central (DNS dinámico).
            if Ruta::new(CONF).exists() {
                crate::ayudante::orden("systemctl", &["restart", &unidad()], None)?;
            }
            Ok(json!({ "activa": activa_sede() }))
        }
        "sede_salir" => {
            let _ = crate::ayudante::orden("systemctl", &["disable", "--now", "--quiet", &unidad()], None);
            for f in [CONF, REGLAS, CLAVE, SYSCTL] {
                let _ = std::fs::remove_file(f);
            }
            let _ = crate::ayudante::orden("iptables", &["-F", "CREWDECK-SEDE"], None);
            let _ = crate::ayudante::orden("iptables", &["-X", "CREWDECK-SEDE"], None);
            for c in ["CREWDECK-SEDE-PRE", "CREWDECK-SEDE-POST"] {
                let _ = crate::ayudante::orden("iptables", &["-t", "nat", "-F", c], None);
                let _ = crate::ayudante::orden("iptables", &["-t", "nat", "-X", c], None);
            }
            Ok(json!({ "activa": false }))
        }
        _ => Err("Acción desconocida".into()),
    }
}

// =====================================================================
// Núcleo: tablas y utilidades
// =====================================================================

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS sedes (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            nombre TEXT NOT NULL UNIQUE,
            ip TEXT NOT NULL UNIQUE,
            clave_publica TEXT NOT NULL UNIQUE,
            secreto TEXT NOT NULL,
            estado TEXT NOT NULL DEFAULT 'pendiente',
            caduca INTEGER NOT NULL,
            red_lan TEXT,
            red_vista TEXT,
            vista_central TEXT,
            visibles TEXT NOT NULL DEFAULT '[]',
            visibles_sede TEXT NOT NULL DEFAULT '[]',
            equipo TEXT NOT NULL DEFAULT '',
            version TEXT NOT NULL DEFAULT '',
            ultimo_latido INTEGER,
            creado INTEGER NOT NULL,
            creado_por TEXT NOT NULL DEFAULT ''
         );",
    )
}

fn ahora() -> i64 {
    crate::datos::ahora()
}

#[derive(Clone)]
struct Sede {
    id: i64,
    nombre: String,
    ip: String,
    clave: String,
    secreto: String,
    estado: String,
    caduca: i64,
    red_lan: Option<String>,
    red_vista: Option<String>,
    vista_central: Option<String>,
    visibles: Value,
    visibles_sede: Value,
    equipo: String,
    version: String,
    ultimo_latido: Option<i64>,
    creado: i64,
    por: String,
}

fn sedes(e: &Estado) -> Vec<Sede> {
    let c = e.0.datos.c();
    let Ok(mut s) = c.prepare(
        "SELECT id,nombre,ip,clave_publica,secreto,estado,caduca,red_lan,red_vista,vista_central,visibles,visibles_sede,equipo,version,ultimo_latido,creado,creado_por FROM sedes ORDER BY nombre COLLATE NOCASE",
    ) else {
        return vec![];
    };
    s.query_map([], |r| {
        Ok(Sede {
            id: r.get(0)?,
            nombre: r.get(1)?,
            ip: r.get(2)?,
            clave: r.get(3)?,
            secreto: r.get(4)?,
            estado: r.get(5)?,
            caduca: r.get(6)?,
            red_lan: r.get(7)?,
            red_vista: r.get(8)?,
            vista_central: r.get(9)?,
            visibles: serde_json::from_str(&r.get::<_, String>(10)?).unwrap_or(json!([])),
            visibles_sede: serde_json::from_str(&r.get::<_, String>(11)?).unwrap_or(json!([])),
            equipo: r.get(12)?,
            version: r.get(13)?,
            ultimo_latido: r.get(14)?,
            creado: r.get(15)?,
            por: r.get(16)?,
        })
    })
    .map(|f| f.flatten().collect())
    .unwrap_or_default()
}

/// IPs de la VPN que usan las sedes (para que los dispositivos no las tomen).
pub(crate) fn ips_usadas(e: &Estado) -> Vec<String> {
    sedes(e).into_iter().map(|s| s.ip).collect()
}

/// Red de casa de la central (la de la interfaz con la ruta por defecto).
fn red_casa() -> Option<(u32, u32)> {
    let (_, redes, _) = crate::vpn::redes_de_casa();
    redes.iter().find_map(|r| {
        let (ip, p) = r.split_once('/')?;
        let p: u32 = p.parse().ok().filter(|p| (16..=30).contains(p))?;
        Some((ipv4(ip)? & mascara(p), p))
    })
}

/// Pares de sede para la VPN de la central: clave, IP y, ya enlazadas, su red y lo que ven de casa.
pub(crate) fn pares_central(e: &Estado) -> Vec<Value> {
    let real = red_casa();
    sedes(e)
        .iter()
        .map(|s| {
            let vistos: Vec<Visible> = leer_visibles(&s.visibles, None).unwrap_or_default();
            let mut sede = json!({ "visibles": json_visibles(&vistos, None) });
            if s.estado == "enlazada" {
                if let Some(r) = &s.red_vista {
                    sede["red"] = json!(r);
                }
                if let (Some(v), Some(r)) = (&s.vista_central, real) {
                    if red_valida(v).is_some_and(|v| v != r) {
                        sede["vista"] = json!(v);
                        sede["real"] = json!(texto_red(r));
                    }
                }
            }
            json!({ "clave": s.clave, "ip": s.ip, "sede": sede })
        })
        .collect()
}

async fn sincronizar_vpn(e: &Estado) -> R<()> {
    let v: Value = e.0.datos.ajuste("vpn").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    if v["activa"] != true {
        return Ok(());
    }
    crate::ayudante::pedir("vpn_pares", crate::vpn::args_pares_actuales(e), Duration::from_secs(60)).await.map(|_| ()).map_err(|m| error(StatusCode::BAD_GATEWAY, &m))
}

fn rol(e: &Estado) -> Option<&'static str> {
    if e.0.datos.ajuste("sede_central").is_some() {
        Some("sede")
    } else if !sedes(e).is_empty() {
        Some("central")
    } else {
        None
    }
}

// =====================================================================
// Central: API
// =====================================================================

/// Estado de los enlaces: las sedes de esta central, o la central de esta sede.
pub async fn estado(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let t = ahora();
    let lista: Vec<Value> = sedes(&e)
        .iter()
        .map(|s| {
            let vista = match (s.red_lan.as_deref().and_then(red_valida), s.red_vista.as_deref().and_then(red_valida)) {
                (Some(l), Some(v)) => Some((l, v)),
                _ => None,
            };
            let de_sede = leer_visibles(&s.visibles_sede, None).unwrap_or_default();
            json!({
                "id": s.id, "nombre": s.nombre, "ip": s.ip, "estado": if s.estado == "pendiente" && s.caduca < t { "caducada" } else { s.estado.as_str() },
                "caduca": s.caduca, "red_sede": s.red_lan, "red_vista": s.red_vista, "traducida": vista.is_some_and(|(l, v)| l != v),
                "vista_central": s.vista_central, "equipo": s.equipo, "version": s.version, "ultimo_latido": s.ultimo_latido,
                "conectada": s.ultimo_latido.is_some_and(|l| t - l < SIN_LATIDO_SEG),
                "visibles": s.visibles, "visibles_sede": json_visibles(&de_sede, vista), "creado": s.creado, "creado_por": s.por,
            })
        })
        .collect();
    let central: Value = central(&e).unwrap_or(Value::Null);
    let central = if central.is_null() {
        Value::Null
    } else {
        let r = crate::ayudante::pedir("sede_estado", json!({}), Duration::from_secs(20)).await.unwrap_or(Value::Null);
        json!({
            "endpoint": central["endpoint"], "puerto": central["puerto"], "ip": central["ip"], "nombre": central["nombre"],
            "red_lan": central["red_lan"], "red_vista": central["red_vista"], "visibles": central["visibles"], "visibles_central": central["visibles_central"],
            "vista_central": central["vista_central"], "red_central": central["red_central"],
            "ultimo_latido": central["ultimo_latido"], "error": central["error"], "activa": r["activa"], "saludo": r["saludo"],
            "conectada": central["ultimo_latido"].as_i64().is_some_and(|l| t - l < SIN_LATIDO_SEG),
        })
    };
    let red = red_casa().map(texto_red);
    Ok(Json(json!({ "rol": rol(&e), "sedes": lista, "central": central, "red_casa": red })))
}

#[derive(Deserialize)]
pub struct NuevaSede {
    nombre: String,
    mi_contrasena: String,
}

/// Crea la invitación de una sede (texto y QR, una sola vez). Necesita la VPN encendida con su dirección pública.
pub async fn invitar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<NuevaSede>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    if e.0.datos.ajuste("sede_central").is_some() {
        return Err(error(StatusCode::CONFLICT, "Este Crewdeck es una sede de otro: las invitaciones se crean en la central"));
    }
    let vpn: Value = e.0.datos.ajuste("vpn").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    if vpn["activa"] != true || vpn["endpoint"].as_str().unwrap_or("").is_empty() {
        return Err(error(StatusCode::CONFLICT, "Primero enciende la VPN (Red → VPN) con la dirección pública de casa"));
    }
    let nombre = p.nombre.trim().to_string();
    if nombre.is_empty() || nombre.chars().count() > 40 || nombre.chars().any(|c| c.is_control()) {
        return Err(error(StatusCode::BAD_REQUEST, "Ponle un nombre de hasta 40 letras (por ejemplo, «Trabajo»)"));
    }
    let t = ahora();
    // Las invitaciones caducadas se quitan al crear otra.
    let _ = e.0.datos.c().execute("DELETE FROM sedes WHERE estado='pendiente' AND caduca < ?1", [t]);
    let lista = sedes(&e);
    if lista.iter().any(|s| s.nombre.eq_ignore_ascii_case(&nombre)) {
        return Err(error(StatusCode::CONFLICT, "Ya hay una sede con ese nombre"));
    }
    if lista.len() >= MAX_SEDES {
        return Err(error(StatusCode::CONFLICT, "Ya hay demasiadas sedes"));
    }
    let subred = vpn["subred"].as_str().unwrap_or("10.73.0.0/24").to_string();
    let s = crate::vpn::subred_valida(&subred).ok_or_else(|| error(StatusCode::INTERNAL_SERVER_ERROR, "Subred de la VPN no válida"))?;
    let mut usadas = crate::vpn::ips_dispositivos(&e);
    usadas.extend(lista.iter().map(|s| s.ip.clone()));
    // Las sedes toman IPs desde arriba (.254) y los dispositivos desde abajo.
    let ip = (2..=254u8).rev().map(|n| format!("{}.{}.{}.{n}", s[0], s[1], s[2])).find(|ip| !usadas.contains(ip)).ok_or_else(|| error(StatusCode::CONFLICT, "No quedan direcciones libres en la VPN"))?;
    let privada = crate::ayudante::orden("wg", &["genkey"], None).map_err(|_| error(StatusCode::NOT_IMPLEMENTED, "Falta WireGuard en el equipo"))?.trim().to_string();
    let publica = crate::ayudante::orden("wg", &["pubkey"], Some(&privada)).map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?.trim().to_string();
    if !crate::vpn::clave_valida(&privada) || !crate::vpn::clave_valida(&publica) {
        return Err(error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudieron generar las claves"));
    }
    let r = crate::ayudante::pedir("vpn_estado", json!({}), Duration::from_secs(30)).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    let publica_central = r["publica"].as_str().unwrap_or("").to_string();
    if !crate::vpn::clave_valida(&publica_central) {
        return Err(error(StatusCode::CONFLICT, "La VPN no está en marcha"));
    }
    let secreto = crate::datos::codigo_aleatorio(32);
    let caduca = t + CADUCA_SEG;
    let id = {
        let c = e.0.datos.c();
        c.execute(
            "INSERT INTO sedes (nombre,ip,clave_publica,secreto,caduca,creado,creado_por) VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![nombre, ip, publica, crate::datos::huella(&secreto), caduca, t, yo.usuario],
        )
        .map_err(|_| error(StatusCode::CONFLICT, "No se pudo guardar la sede"))?;
        c.last_insert_rowid()
    };
    if let Err(x) = sincronizar_vpn(&e).await {
        let _ = e.0.datos.c().execute("DELETE FROM sedes WHERE id=?1", [id]);
        return Err(x);
    }
    use base64::Engine;
    let datos = json!({
        "e": vpn["endpoint"], "p": vpn["puerto"].as_u64().unwrap_or(51820), "k": publica_central, "s": subred, "i": ip,
        "x": privada, "t": secreto, "w": e.0.config.puerto, "n": crate::sistema::nombre_equipo(), "c": caduca,
    });
    let texto = format!("{PREFIJO}{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(datos.to_string()));
    crate::bitacora::anotar(&e, "sistema", &format!("{} creó la invitación de la sede «{nombre}»", yo.usuario), json!({ "ruta": "red" }));
    Ok((StatusCode::CREATED, Json(json!({ "id": id, "nombre": nombre, "ip": ip, "caduca": caduca, "invitacion": texto, "qr_svg": crate::totp::qr_svg(&texto) }))))
}

#[derive(Deserialize)]
pub struct CambioSede {
    visibles: Value,
}

/// Qué ve una sede de la red de casa (por defecto, nada): IPs de la red de casa, con puerto o enteras.
pub async fn cambiar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<CambioSede>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let s = sedes(&e).into_iter().find(|s| s.id == id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa sede no existe"))?;
    let casa = red_casa().ok_or_else(|| error(StatusCode::CONFLICT, "No se encontró la red de casa"))?;
    let v = leer_visibles(&p.visibles, Some(casa)).map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    let j = json_visibles(&v, None);
    e.0.datos.c().execute("UPDATE sedes SET visibles=?1 WHERE id=?2", params![j.to_string(), id]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    sincronizar_vpn(&e).await?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} cambió lo que ve la sede «{}» de casa ({} equipos)", yo.usuario, s.nombre, v.len()), json!({ "ruta": "red" }));
    Ok(Json(json!({ "visibles": j })))
}

#[derive(Deserialize)]
pub struct ConContrasena {
    mi_contrasena: String,
}

pub async fn quitar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<ConContrasena>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let s = sedes(&e).into_iter().find(|s| s.id == id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa sede no existe"))?;
    e.0.datos.c().execute("DELETE FROM sedes WHERE id=?1", [id]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo quitar"))?;
    crate::monitoreo::cerrar_por_prefijo(&e, 0, &format!("sede:{id}"));
    sincronizar_vpn(&e).await?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} quitó la sede «{}»", yo.usuario, s.nombre), json!({ "ruta": "red" }));
    Ok(Json(json!({ "quitada": id })))
}

#[derive(Deserialize)]
pub struct Latido {
    red_lan: String,
    #[serde(default)]
    visibles: Value,
    #[serde(default)]
    equipo: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    adios: bool,
}

/// Elige la red con la que la central verá a la sede: la suya si no choca con nada de aquí; si choca, 10.1xx.0.0.
fn elegir_vista(lan: (u32, u32), ocupadas: &[(u32, u32)], id: i64) -> Option<(u32, u32)> {
    if !ocupadas.iter().any(|o| se_pisan(*o, lan)) {
        return Some(lan);
    }
    (0..150u32).map(|k| ((100 + (id as u32 + k) % 150) << 16 | 10 << 24, lan.1)).find(|c| !ocupadas.iter().any(|o| se_pisan(*o, *c)) && !se_pisan(*c, lan))
}

/// Redes que ya usa la central: sus rutas (casa, Docker, la VPN) y las de las otras sedes.
fn redes_ocupadas(e: &Estado, menos: i64) -> Vec<(u32, u32)> {
    let mut v: Vec<(u32, u32)> = vec![];
    let rutas: Vec<Value> = crate::ayudante::orden("ip", &["-j", "-4", "route", "show"], None).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    for d in rutas.iter().filter(|r| r["dev"].as_str() != Some("crewdeck0") || r["dst"].as_str().is_some_and(|d| d.ends_with("/24"))).filter_map(|r| r["dst"].as_str()) {
        let (i, p) = d.split_once('/').unwrap_or((d, "32"));
        if let (Some(i), Ok(p)) = (ipv4(i), p.parse::<u32>()) {
            if p <= 32 && d != "default" {
                v.push((i & mascara(p), p));
            }
        }
    }
    for s in sedes(e).into_iter().filter(|s| s.id != menos) {
        if let Some(r) = s.red_vista.as_deref().and_then(red_valida) {
            v.push(r);
        }
    }
    v
}

/// La sede se presenta y da señales de vida (por el túnel, con su secreto). Devuelve lo que puede ver de casa.
pub async fn latido(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Latido>) -> R<Json<Value>> {
    let secreto = h.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("").to_string();
    let origen = dir.ip().to_string();
    let huella = crate::datos::huella(&secreto);
    let s = sedes(&e).into_iter().find(|s| s.ip == origen && s.secreto == huella).ok_or_else(|| error(StatusCode::UNAUTHORIZED, "Esta sede no está enlazada con este Crewdeck"))?;
    let t = ahora();
    if p.adios {
        let _ = e.0.datos.c().execute("DELETE FROM sedes WHERE id=?1", [s.id]);
        crate::monitoreo::cerrar_por_prefijo(&e, 0, &format!("sede:{}", s.id));
        // El par se quita después de contestar: si no, la respuesta ya no puede volver por el túnel.
        let e2 = e.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let _ = sincronizar_vpn(&e2).await;
        });
        crate::bitacora::anotar(&e, "sistema", &format!("La sede «{}» se desenlazó", s.nombre), json!({ "ruta": "red" }));
        crate::telegram::avisar_admins(&e, &format!("La sede «{}» se desenlazó desde su Crewdeck", s.nombre));
        return Ok(Json(json!({ "adios": true })));
    }
    let lan = red_valida(p.red_lan.trim()).ok_or_else(|| error(StatusCode::BAD_REQUEST, "La red local de la sede debe ser una red privada de /16 a /30"))?;
    let visibles_sede = leer_visibles(&p.visibles, Some(lan)).map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    let equipo: String = p.equipo.chars().filter(|c| !c.is_control()).take(64).collect();
    let version: String = p.version.chars().filter(|c| !c.is_control()).take(32).collect();
    let casa = red_casa();
    let mut cambio = false;
    let (red_vista, vista_central) = if s.estado == "pendiente" {
        if s.caduca < t {
            return Err(error(StatusCode::GONE, "La invitación caducó: pide otra en la central"));
        }
        let vista = elegir_vista(lan, &redes_ocupadas(&e, s.id), s.id).ok_or_else(|| error(StatusCode::CONFLICT, "No hay una red libre para traducir la de la sede"))?;
        let vc = casa.map(|c| if se_pisan(c, lan) || se_pisan(c, vista) { ((VISTA_CENTRAL[0] as u32) << 24 | (VISTA_CENTRAL[1] as u32) << 16, c.1) } else { c });
        let _ = e.0.datos.c().execute(
            "UPDATE sedes SET estado='enlazada', red_lan=?1, red_vista=?2, vista_central=?3 WHERE id=?4",
            params![texto_red(lan), texto_red(vista), vc.map(texto_red), s.id],
        );
        crate::bitacora::anotar(&e, "sistema", &format!("La sede «{}» quedó enlazada (su red {} se ve como {})", s.nombre, texto_red(lan), texto_red(vista)), json!({ "ruta": "red" }));
        cambio = true;
        (vista, vc)
    } else {
        if s.red_lan.as_deref() != Some(texto_red(lan).as_str()) {
            return Err(error(StatusCode::CONFLICT, "La red local de la sede cambió: quita la sede y vuelve a enlazarla"));
        }
        (s.red_vista.as_deref().and_then(red_valida).unwrap_or(lan), s.vista_central.as_deref().and_then(red_valida))
    };
    let _ = e.0.datos.c().execute(
        "UPDATE sedes SET ultimo_latido=?1, visibles_sede=?2, equipo=?3, version=?4 WHERE id=?5",
        params![t, json_visibles(&visibles_sede, None).to_string(), equipo, version, s.id],
    );
    if cambio {
        sincronizar_vpn(&e).await?;
    }
    crate::monitoreo::aviso_externo(&e, 0, &crate::sistema::nombre_equipo(), &format!("sede:{}", s.id), false, "", &format!("la sede «{}» vuelve a responder", s.nombre));
    let vistos = leer_visibles(&s.visibles, None).unwrap_or_default();
    let traduccion = match (casa, vista_central) {
        (Some(c), Some(v)) if c != v => Some((c, v)),
        _ => None,
    };
    let vpn: Value = e.0.datos.ajuste("vpn").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    Ok(Json(json!({
        "nombre": s.nombre, "red_vista": texto_red(red_vista), "vista_central": vista_central.map(texto_red), "red_central": casa.map(texto_red),
        "visibles_central": json_visibles(&vistos, traduccion), "subred": vpn["subred"], "central": crate::sistema::nombre_equipo(),
    })))
}

// =====================================================================
// Sede: API
// =====================================================================

#[derive(Deserialize)]
pub struct Unirse {
    invitacion: String,
    mi_contrasena: String,
}

fn leer_invitacion(t: &str) -> Option<Value> {
    use base64::Engine;
    let b = t.trim().strip_prefix(PREFIJO)?;
    let v: Value = serde_json::from_slice(&base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(b).ok()?).ok()?;
    v.is_object().then_some(v)
}

fn central(e: &Estado) -> Option<Value> {
    // Cifrado con la llave de la bóveda (columnas.rs): lleva el secreto del enlace.
    e.0.datos.ajuste("sede_central").and_then(|s| crate::columnas::abrir(&s)).and_then(|s| serde_json::from_str(&s).ok())
}

fn guardar_central(e: &Estado, v: &Value) {
    match crate::columnas::sellar(&v.to_string()) {
        Ok(c) => {
            let _ = e.0.datos.poner_ajuste("sede_central", &c);
        }
        Err(m) => eprintln!("No se guardó el enlace con la central: {m}"),
    }
}

/// Argumentos para el ayudante de esta sede a partir de lo guardado.
fn args_sede(c: &Value) -> Value {
    let central: Vec<Value> = c["visibles_central"].as_array().cloned().unwrap_or_default().iter().filter_map(|x| x["ip"].as_str().map(|s| json!(s))).collect();
    json!({
        "endpoint": c["endpoint"], "puerto": c["puerto"], "publica_central": c["publica_central"], "subred": c["subred"], "ip": c["ip"],
        "red_lan": c["red_lan"], "red_vista": c["red_vista"], "central": central, "visibles": c["visibles"],
    })
}

/// Enlaza este Crewdeck como sede de otro con la invitación que dio la central.
pub async fn unirse(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Unirse>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    if central(&e).is_some() {
        return Err(error(StatusCode::CONFLICT, "Este Crewdeck ya es sede de otro: desenlázalo antes"));
    }
    if !sedes(&e).is_empty() {
        return Err(error(StatusCode::CONFLICT, "Este Crewdeck es central de otras sedes: no puede ser sede a la vez"));
    }
    let inv = leer_invitacion(&p.invitacion).ok_or_else(|| error(StatusCode::BAD_REQUEST, "Esa invitación no es válida: cópiala completa, empieza por «crewdeck-sede1:»"))?;
    if inv["c"].as_i64().unwrap_or(0) < ahora() {
        return Err(error(StatusCode::GONE, "La invitación caducó: pide otra en la central"));
    }
    let lan = red_casa().ok_or_else(|| error(StatusCode::CONFLICT, "No se encontró la red local de este equipo (debe ser de /16 a /30)"))?;
    let panel = inv["w"].as_u64().filter(|p| (1..=65535).contains(p)).ok_or_else(|| error(StatusCode::BAD_REQUEST, "Invitación incompleta"))?;
    let s = crate::vpn::subred_valida(inv["s"].as_str().unwrap_or("")).ok_or_else(|| error(StatusCode::BAD_REQUEST, "Invitación incompleta"))?;
    let mut c = json!({
        "endpoint": inv["e"], "puerto": inv["p"], "publica_central": inv["k"], "subred": inv["s"], "ip": inv["i"], "nombre": inv["n"],
        "panel": format!("http://{}.{}.{}.1:{panel}", s[0], s[1], s[2]), "red_lan": texto_red(lan), "red_vista": texto_red(lan),
        "visibles": [], "visibles_central": [], "secreto": inv["t"],
    });
    let mut args = args_sede(&c);
    args["privada"] = inv["x"].clone();
    crate::ayudante::pedir("sede_unir", args, Duration::from_secs(60)).await.map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    // Primer latido: la central confirma y dice con qué red nos ve. Se reintenta mientras el túnel se levanta.
    let mut ultimo = String::new();
    for _ in 0..6 {
        match enviar_latido_en(&c, false, 8).await {
            Ok(r) => {
                aplicar_respuesta(&mut c, &r);
                c["ultimo_latido"] = json!(ahora());
                guardar_central(&e, &c);
                crate::ayudante::pedir("sede_reglas", args_sede(&c), Duration::from_secs(60)).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
                crate::bitacora::anotar(&e, "sistema", &format!("{} enlazó este Crewdeck como sede «{}» de {}", yo.usuario, c["nombre_sede"].as_str().unwrap_or(""), c["nombre"].as_str().unwrap_or("la central")), json!({ "ruta": "red" }));
                return Ok(Json(json!({ "enlazada": true, "nombre": c["nombre_sede"], "red_vista": c["red_vista"], "central": c["nombre"] })));
            }
            Err(m) if m.starts_with("4") => {
                ultimo = m;
                break;
            }
            Err(m) => ultimo = m,
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    let _ = crate::ayudante::pedir("sede_salir", json!({}), Duration::from_secs(60)).await;
    Err(error(StatusCode::BAD_GATEWAY, &format!("No se pudo hablar con la central por el túnel ({ultimo}). Revisa que su puerto UDP esté abierto en el router y que la dirección sea la correcta.")))
}

async fn enviar_latido(e: &Estado, c: &Value, adios: bool) -> Result<Value, String> {
    let _ = e;
    enviar_latido_en(c, adios, 15).await
}

async fn enviar_latido_en(c: &Value, adios: bool, segundos: u64) -> Result<Value, String> {
    let url = format!("{}/api/sedes/latido", c["panel"].as_str().unwrap_or(""));
    let cuerpo = json!({ "red_lan": c["red_lan"], "visibles": c["visibles"], "equipo": crate::sistema::nombre_equipo(), "version": env!("CARGO_PKG_VERSION"), "adios": adios });
    crate::modo_equipo::http(&url, c["secreto"].as_str(), Some(&cuerpo), segundos).await
}

fn aplicar_respuesta(c: &mut Value, r: &Value) -> bool {
    let antes = (c["red_vista"].clone(), c["visibles_central"].clone());
    c["red_vista"] = r["red_vista"].clone();
    c["visibles_central"] = r["visibles_central"].clone();
    c["vista_central"] = r["vista_central"].clone();
    c["red_central"] = r["red_central"].clone();
    c["nombre_sede"] = r["nombre"].clone();
    c["nombre"] = r["central"].clone();
    c["error"] = Value::Null;
    antes != (c["red_vista"].clone(), c["visibles_central"].clone())
}

#[derive(Deserialize)]
pub struct CambioCentral {
    visibles: Value,
}

/// Qué ve la central de la red de esta sede (por defecto, nada).
pub async fn cambiar_central(State(e): State<Estado>, h: HeaderMap, Json(p): Json<CambioCentral>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let mut c = central(&e).ok_or_else(|| error(StatusCode::NOT_FOUND, "Este Crewdeck no es sede de otro"))?;
    let lan = c["red_lan"].as_str().and_then(red_valida).ok_or_else(|| error(StatusCode::INTERNAL_SERVER_ERROR, "Red local guardada no válida"))?;
    let v = leer_visibles(&p.visibles, Some(lan)).map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    c["visibles"] = json_visibles(&v, None);
    crate::ayudante::pedir("sede_reglas", args_sede(&c), Duration::from_secs(60)).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    guardar_central(&e, &c);
    if let Ok(r) = enviar_latido(&e, &c, false).await {
        aplicar_respuesta(&mut c, &r);
        c["ultimo_latido"] = json!(ahora());
        guardar_central(&e, &c);
    }
    crate::bitacora::anotar(&e, "sistema", &format!("{} cambió lo que ve la central de esta sede ({} equipos)", yo.usuario, v.len()), json!({ "ruta": "red" }));
    Ok(Json(json!({ "visibles": c["visibles"] })))
}

/// Desenlaza esta sede: avisa a la central (si se puede) y quita el túnel y sus reglas.
pub async fn salir(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<ConContrasena>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let c = central(&e).ok_or_else(|| error(StatusCode::NOT_FOUND, "Este Crewdeck no es sede de otro"))?;
    let avisada = enviar_latido(&e, &c, true).await.is_ok();
    crate::ayudante::pedir("sede_salir", json!({}), Duration::from_secs(60)).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    let _ = e.0.datos.c().execute("DELETE FROM ajustes WHERE clave='sede_central'", []);
    crate::monitoreo::cerrar_por_prefijo(&e, 0, "sede_central");
    crate::bitacora::anotar(&e, "sistema", &format!("{} desenlazó esta sede de {}", yo.usuario, c["nombre"].as_str().unwrap_or("la central")), json!({ "ruta": "red" }));
    Ok(Json(json!({ "desenlazada": true, "central_avisada": avisada })))
}

// =====================================================================
// Vigilancia de los enlaces
// =====================================================================

pub fn al_arrancar(e: Estado) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(20)).await;
        let mut fallos = 0u32;
        loop {
            let t = ahora();
            // Central: sedes que dejaron de dar señales.
            for s in sedes(&e).into_iter().filter(|s| s.estado == "enlazada") {
                let callada = s.ultimo_latido.is_none_or(|l| t - l >= SIN_LATIDO_SEG);
                if callada {
                    crate::monitoreo::aviso_externo(
                        &e,
                        0,
                        &crate::sistema::nombre_equipo(),
                        &format!("sede:{}", s.id),
                        true,
                        &format!("la sede «{}» no responde por la VPN", s.nombre),
                        "",
                    );
                }
            }
            // Sede: latido a la central.
            if let Some(mut c) = central(&e) {
                match enviar_latido(&e, &c, false).await {
                    Ok(r) => {
                        fallos = 0;
                        let cambio = aplicar_respuesta(&mut c, &r);
                        c["ultimo_latido"] = json!(t);
                        guardar_central(&e, &c);
                        if cambio {
                            if let Err(m) = crate::ayudante::pedir("sede_reglas", args_sede(&c), Duration::from_secs(60)).await {
                                eprintln!("Sedes: no se pudieron poner al día las reglas: {m}");
                            }
                        }
                        crate::monitoreo::aviso_externo(&e, 0, &crate::sistema::nombre_equipo(), "sede_central", false, "", "vuelve el enlace con la central");
                    }
                    Err(m) => {
                        fallos += 1;
                        c["error"] = json!(m);
                        guardar_central(&e, &c);
                        let sin = c["ultimo_latido"].as_i64().is_none_or(|l| t - l >= SIN_LATIDO_SEG);
                        if sin {
                            crate::monitoreo::aviso_externo(
                                &e,
                                0,
                                &crate::sistema::nombre_equipo(),
                                "sede_central",
                                true,
                                &format!("sin enlace con la central {} ({m})", c["nombre"].as_str().unwrap_or("")),
                                "",
                            );
                        }
                        // Cada 3 fallos, reiniciar el túnel (vuelve a resolver la dirección de la central).
                        if fallos % 3 == 0 {
                            let _ = crate::ayudante::pedir("sede_reconectar", json!({}), Duration::from_secs(60)).await;
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    });
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn redes() {
        assert_eq!(red_valida("192.168.0.0/24"), Some((ipv4("192.168.0.0").unwrap(), 24)));
        for m in ["192.168.0.1/24", "8.8.8.0/24", "10.0.0.0/8", "192.168.0.0/31", "192.168.0.0", "192.168.0.0/24 ", "10.0.0.0/16\n-j ACCEPT"] {
            assert!(red_valida(m).is_none(), "{m}");
        }
        let lan = red_valida("192.168.0.0/24").unwrap();
        let v = red_valida("10.101.0.0/24").unwrap();
        assert_eq!(texto_ip(traducir(ipv4("192.168.0.37").unwrap(), lan, v)), "10.101.0.37");
        // Choca con casa → red propia que no choca con nada.
        let ocupadas = vec![lan, red_valida("10.73.0.0/24").unwrap(), red_valida("10.101.0.0/24").unwrap()];
        let e = elegir_vista(lan, &ocupadas, 1).unwrap();
        assert!(e != lan && !ocupadas.iter().any(|o| se_pisan(*o, e)) && e.1 == 24, "{}", texto_red(e));
        assert_eq!(elegir_vista(red_valida("192.168.5.0/24").unwrap(), &ocupadas, 1), red_valida("192.168.5.0/24"));
    }

    #[test]
    fn visibles_y_reglas() {
        let lan = red_valida("192.168.0.0/24").unwrap();
        let v = leer_visibles(&json!([{ "ip": "192.168.0.20", "puerto": 554, "nombre": "Cámara" }, { "ip": "192.168.0.5" }]), Some(lan)).unwrap();
        assert_eq!(v.len(), 2);
        for malo in [json!([{ "ip": "192.168.1.20" }]), json!([{ "ip": "192.168.0.20", "puerto": 0 }]), json!([{ "ip": "192.168.0.20 -j ACCEPT" }]), json!("x")] {
            assert!(leer_visibles(&malo, Some(lan)).is_err(), "{malo}");
        }
        let r = reglas_permitir("CREWDECK-SEDE", None, &v, "ACCEPT");
        assert!(r.contains("-d 192.168.0.20/32 -p tcp --dport 554 -j ACCEPT") && r.contains("-d 192.168.0.5/32 -j ACCEPT"));
        let s = leer_sede_central("10.73.0.254", &json!({ "red": "10.101.0.0/24", "visibles": [{ "ip": "192.168.0.9", "puerto": 8096 }], "vista": "10.99.0.0/24", "real": "192.168.0.0/24" })).unwrap();
        let t = reglas_central(&[s], "10.73.0.1", 8080);
        assert!(t.contains("-A CREWDECK-SEDES -s 10.73.0.254/32 -d 10.73.0.1/32 -p tcp --dport 8080 -j RETURN"));
        assert!(t.contains("-s 10.73.0.254/32 -d 192.168.0.9/32 -p tcp --dport 8096 -j RETURN"));
        assert!(t.contains("-A CREWDECK-SEDES -s 10.101.0.0/24 -j DROP") && t.contains("-j NETMAP --to 192.168.0.0/24"));
        assert!(leer_sede_central("10.73.0.254", &json!({ "vista": "10.99.0.0/16", "real": "192.168.0.0/24" })).is_err());
    }

    #[test]
    fn invitacion() {
        use base64::Engine;
        let t = format!("{PREFIJO}{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json!({ "e": "casa.ejemplo.mx" }).to_string()));
        assert_eq!(leer_invitacion(&t).unwrap()["e"], "casa.ejemplo.mx");
        assert!(leer_invitacion("crewdeck-sede1:###").is_none() && leer_invitacion("otra cosa").is_none());
    }
}
