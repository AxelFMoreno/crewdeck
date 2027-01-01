//! Red (DISENO §5.21), primera parte: solo lectura. Interfaces, direcciones, puerta de enlace, DNS,
//! nombre del equipo y puertos abiertos con qué programa o app los usa.
//! Cambiar la red (con cuenta atrás que la deshace sola) va en una parte posterior.

use crate::api::{admin, error, Estado, R};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

async fn salida(prog: &str, args: &[&str]) -> Option<String> {
    let o = tokio::time::timeout(Duration::from_secs(10), tokio::process::Command::new(prog).args(args).env("LANG", "C").kill_on_drop(true).output()).await.ok()?.ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).to_string())
}

fn leer(p: String) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

/// cable, wifi o virtual (Docker, puentes, VPN…).
fn tipo(nombre: &str) -> &'static str {
    let base = format!("/sys/class/net/{nombre}");
    if Path::new(&format!("{base}/wireless")).exists() || Path::new(&format!("{base}/phy80211")).exists() {
        "wifi"
    } else if Path::new(&format!("{base}/device")).exists() {
        "cable"
    } else {
        "virtual"
    }
}

fn uso_virtual(n: &str) -> Option<&'static str> {
    if n == "docker0" || n.starts_with("br-") || n.starts_with("veth") {
        Some("docker")
    } else if n.starts_with("virbr") || n.starts_with("vnet") {
        Some("máquinas virtuales")
    } else if n.starts_with("tailscale") || n.starts_with("wg") || n.starts_with("tun") || n.starts_with("zt") {
        Some("vpn")
    } else {
        None
    }
}

fn interfaces(addr: &str, rutas: &[Value]) -> Vec<Value> {
    let l: Vec<Value> = serde_json::from_str(addr).unwrap_or_default();
    let mut v = vec![];
    for i in l {
        let n = i["ifname"].as_str().unwrap_or("").to_string();
        if n.is_empty() || i["link_type"] == "loopback" {
            continue;
        }
        let t = tipo(&n);
        let (mut v4, mut v6) = (vec![], vec![]);
        let mut dhcp = false;
        for a in i["addr_info"].as_array().into_iter().flatten() {
            let d = format!("{}/{}", a["local"].as_str().unwrap_or(""), a["prefixlen"]);
            if a["dynamic"].as_bool().unwrap_or(false) && a["family"] == "inet" {
                dhcp = true;
            }
            match a["family"].as_str() {
                Some("inet") => v4.push(d),
                Some("inet6") => v6.push(json!({ "direccion": d, "ambito": a["scope"] })),
                _ => {}
            }
        }
        let velocidad = leer(format!("/sys/class/net/{n}/speed")).and_then(|s| s.parse::<i64>().ok()).filter(|x| *x > 0);
        let puerta: Vec<&str> = rutas.iter().filter(|r| r["dst"] == "default" && r["dev"] == n.as_str()).filter_map(|r| r["gateway"].as_str()).collect();
        let dhcp = dhcp || rutas.iter().any(|r| r["dev"] == n.as_str() && r["protocol"] == "dhcp");
        v.push(json!({
            "nombre": n, "tipo": t, "uso": uso_virtual(&n), "mac": i["address"], "estado": i["operstate"].as_str().map(|s| s.to_lowercase()),
            "conectada": i["flags"].as_array().is_some_and(|f| f.iter().any(|x| x == "LOWER_UP")),
            "mtu": i["mtu"], "velocidad_mbps": velocidad, "ipv4": v4, "ipv6": v6, "dhcp": dhcp, "puerta_enlace": puerta,
        }));
    }
    // Primero las físicas conectadas; al final lo virtual.
    v.sort_by_key(|x| (x["tipo"] == "virtual", !x["conectada"].as_bool().unwrap_or(false), x["nombre"].as_str().unwrap_or("").to_string()));
    v
}

fn dns(resolvectl: Option<&str>) -> Vec<String> {
    let mut v: Vec<String> = vec![];
    if let Some(s) = resolvectl {
        for l in s.lines() {
            if let Some((_, d)) = l.split_once(':') {
                v.extend(d.split_whitespace().map(String::from));
            }
        }
    }
    if v.is_empty() {
        v = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default().lines().filter_map(|l| l.strip_prefix("nameserver ")).map(|x| x.trim().to_string()).collect();
    }
    let mut vistos = std::collections::HashSet::new();
    v.retain(|x| vistos.insert(x.clone()));
    v
}

async fn gestor() -> &'static str {
    let activo = |s: &'static str| async move { tokio::process::Command::new("systemctl").args(["is-active", "--quiet", s]).status().await.is_ok_and(|x| x.success()) };
    if activo("NetworkManager").await {
        "NetworkManager"
    } else if activo("systemd-networkd").await {
        if std::fs::read_dir("/etc/netplan").is_ok_and(|mut d| d.next().is_some()) { "netplan (systemd-networkd)" } else { "systemd-networkd" }
    } else if Path::new("/etc/network/interfaces").exists() {
        "ifupdown"
    } else {
        "desconocido"
    }
}

/// Analiza `ss -ltnupH`. Lo usa el ayudante (root, ve todos los procesos) o el núcleo como respaldo.
pub fn analizar_ss(s: &str) -> Vec<Value> {
    let mut v = vec![];
    for l in s.lines() {
        let c: Vec<&str> = l.split_whitespace().collect();
        if c.len() < 5 {
            continue;
        }
        let proto = c[0];
        let Some((dir, puerto)) = c[4].rsplit_once(':') else { continue };
        let Ok(puerto) = puerto.parse::<u16>() else { continue };
        let dir = dir.trim_start_matches('[').trim_end_matches(']');
        let dir = dir.split('%').next().unwrap_or(dir).to_string();
        let proceso = l.split("((\"").nth(1).and_then(|x| x.split('"').next()).map(String::from);
        // Todos los procesos que comparten el socket (`users:(("a",pid=1,fd=3),("b",pid=2,fd=3))`).
        let pids: Vec<u32> = l.split("pid=").skip(1).filter_map(|x| x.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()).collect();
        v.push(json!({ "proto": proto, "direccion": dir, "puerto": puerto, "proceso": proceso, "pids": pids }));
    }
    v
}

pub fn puertos_root() -> Result<Value, String> {
    crate::ayudante::orden("ss", &["-ltnupH"], None).map(|s| json!(analizar_ss(&s)))
}

/// Nombre de los servicios habituales. `ss -p` no siempre puede decir el proceso (el ayudante no tiene permiso
/// para mirar dentro de otros procesos, a propósito): para esos se usa esta lista.
fn conocido(puerto: u16, proto: &str) -> Option<&'static str> {
    Some(match (puerto, proto) {
        (22, "tcp") => "SSH",
        (53, _) => "DNS",
        (67, "udp") => "Servidor DHCP",
        (80, "tcp") => "Web (HTTP)",
        (111, _) => "rpcbind (NFS)",
        (123, "udp") | (323, "udp") => "Hora (NTP)",
        (137, "udp") | (138, "udp") | (139, "tcp") | (445, "tcp") => "Samba (SMB)",
        (443, "tcp") => "Web (HTTPS)",
        (631, _) => "Impresoras (CUPS)",
        (2049, _) => "NFS",
        (3702, "udp") | (5357, "tcp") => "Descubrimiento de Windows (WSD)",
        (5353, "udp") => "mDNS (Avahi)",
        (41641, "udp") => "Tailscale",
        (51820, "udp") => "WireGuard",
        _ => return None,
    })
}

fn local(d: &str) -> bool {
    d.starts_with("127.") || d == "::1"
}

async fn puertos(puerto_crewdeck: u16) -> (Vec<Value>, bool) {
    let (l, completos) = match crate::ayudante::pedir("puertos", json!({}), Duration::from_secs(15)).await {
        Ok(v) => (v.as_array().cloned().unwrap_or_default(), true),
        Err(_) => (salida("ss", &["-ltnupH"]).await.map(|s| analizar_ss(&s)).unwrap_or_default(), false),
    };
    let docker = crate::docker::puertos_publicados().await;
    // Se agrupa por protocolo + puerto: un mismo servicio suele escuchar en IPv4 e IPv6.
    let mut g: BTreeMap<(u16, String), Value> = BTreeMap::new();
    for p in l {
        let puerto = p["puerto"].as_u64().unwrap_or(0) as u16;
        let proto = p["proto"].as_str().unwrap_or("").to_string();
        let dir = p["direccion"].as_str().unwrap_or("").to_string();
        // UDP de clientes DHCP y similares no son «puertos abiertos» de interés.
        if proto == "udp" && (puerto == 68 || puerto == 546) {
            continue;
        }
        let e = g.entry((puerto, proto.clone())).or_insert_with(|| json!({ "puerto": puerto, "proto": proto, "direcciones": [], "proceso": p["proceso"] }));
        if let Some(a) = e["direcciones"].as_array_mut() {
            if !a.iter().any(|x| *x == dir) {
                a.push(json!(dir));
            }
        }
    }
    let v = g
        .into_values()
        .map(|mut x| {
            let puerto = x["puerto"].as_u64().unwrap_or(0) as u16;
            let solo_local = x["direcciones"].as_array().is_some_and(|a| a.iter().all(|d| local(d.as_str().unwrap_or(""))));
            x["solo_local"] = json!(solo_local);
            x["contenedor"] = json!(docker.get(&puerto));
            let es_crewdeck = puerto == puerto_crewdeck && x["proto"] == "tcp";
            x["crewdeck"] = json!(es_crewdeck);
            let servicio = if es_crewdeck {
                Some("Crewdeck".to_string())
            } else if let Some(c) = docker.get(&puerto) {
                Some(format!("App: {c}"))
            } else {
                x["proceso"].as_str().map(String::from).or_else(|| conocido(puerto, x["proto"].as_str().unwrap_or("")).map(String::from))
            };
            x["servicio"] = json!(servicio);
            x
        })
        .collect();
    (v, completos)
}

pub async fn estado(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let addr = salida("ip", &["-j", "addr"]).await.ok_or_else(|| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer la red (falta la orden ip)"))?;
    let mut rutas: Vec<Value> = salida("ip", &["-j", "route"]).await.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    rutas.extend(salida("ip", &["-j", "-6", "route"]).await.and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok()).unwrap_or_default());
    let mut ifs = interfaces(&addr, &rutas);
    // Wifi: a qué red está conectada y qué guardó Crewdeck (sin la clave).
    if ifs.iter().any(|i| i["tipo"] == "wifi") {
        let guardado = crate::ayudante::pedir("red_wifi_estado", json!({}), Duration::from_secs(5)).await.unwrap_or(json!({}));
        for i in ifs.iter_mut().filter(|i| i["tipo"] == "wifi") {
            let n = i["nombre"].as_str().unwrap_or("").to_string();
            let link = salida("iw", &["dev", &n, "link"]).await.unwrap_or_default();
            let senal = link.lines().find_map(|l| l.trim().strip_prefix("signal: ")).and_then(|x| x.split_whitespace().next()).and_then(|x| x.parse::<f64>().ok());
            i["wifi"] = json!({ "ssid": ssid_conectado(&link), "senal_dbm": senal, "guardada": guardado.get(&n) });
        }
    }
    let principal = rutas.iter().find(|r| r["dst"] == "default").map(|r| json!({ "interfaz": r["dev"], "puerta_enlace": r["gateway"], "ip": r["prefsrc"] }));
    let (p, completos) = puertos(e.0.config.puerto).await;
    let pendiente = crate::ayudante::pedir("red_pendiente", json!({}), Duration::from_secs(5)).await.unwrap_or(Value::Null);
    Ok(Json(json!({
        "pendiente": pendiente,
        "nombre_equipo": crate::sistema::nombre_equipo(),
        "gestor": gestor().await,
        "principal": principal,
        "dns": dns(salida("resolvectl", &["dns"]).await.as_deref()),
        "interfaces": ifs,
        "puertos": p,
        "puertos_completos": completos,
    })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn ss() {
        let s = "udp UNCONN 0 0 127.0.0.53%lo:53 0.0.0.0:* users:((\"systemd-resolve\",pid=709,fd=16))\n\
                 tcp LISTEN 0 128 0.0.0.0:8080 0.0.0.0:* users:((\"crewdeck\",pid=1,fd=17))\n\
                 tcp LISTEN 0 128 [::]:22 [::]:*\n";
        let v = analizar_ss(s);
        assert_eq!(v[1]["pids"], json!([1]));
        assert_eq!(v[2]["pids"], json!([]));
        assert_eq!(analizar_ss("tcp LISTEN 0 511 0.0.0.0:3090 0.0.0.0:* users:((\"node\",pid=26866,fd=18),(\"node\",pid=27001,fd=18))\n")[0]["pids"], json!([26866, 27001]));
        assert_eq!(v.len(), 3);
        assert_eq!(v[0]["direccion"], "127.0.0.53");
        assert_eq!(v[1]["puerto"], 8080);
        assert_eq!(v[1]["proceso"], "crewdeck");
        assert_eq!(v[2]["direccion"], "::");
        assert!(v[2]["proceso"].is_null());
    }

    #[test]
    fn dns_de_resolvectl() {
        let r = "Global:\nLink 2 (enp1s0): 192.168.122.1 1.1.1.1\nLink 3 (docker0):\n";
        assert_eq!(dns(Some(r)), vec!["192.168.122.1", "1.1.1.1"]);
    }
}

// ======================================================================
// S4f: cambiar la red con cuenta atrás. Lado root (ayudante).
// ======================================================================

/// Configuración que escribe Crewdeck (netplan, encima de la del sistema). Solo lo que tocó Crewdeck.
const NETPLAN_CREWDECK: &str = "/etc/netplan/90-crewdeck.yaml";
/// Lo que pidió la persona por interfaz (el YAML se genera de aquí).
const ESTADO_RED: &str = "/etc/crewdeck/red.json";
pub const SEGUNDOS_CONFIRMAR: u64 = 60;
/// Marca en disco de un cambio sin confirmar: si el ayudante o el equipo se reinician en la cuenta atrás, al arrancar se deshace.
const MARCA_PENDIENTE: &str = "/etc/crewdeck/red-pendiente.json";
/// Segundos entre responder y aplicar el cambio.
const RETRASO: u64 = 2;

struct Pendiente {
    token: String,
    interfaz: String,
    hasta: std::time::Instant,
    anterior_estado: Option<String>,
    anterior_yaml: Option<String>,
}

static PENDIENTE: std::sync::Mutex<Option<Pendiente>> = std::sync::Mutex::new(None);

pub(crate) fn ipv4_valida(s: &str) -> bool {
    let p: Vec<&str> = s.split('.').collect();
    p.len() == 4 && p.iter().all(|x| !x.is_empty() && x.len() <= 3 && x.chars().all(|c| c.is_ascii_digit()) && x.parse::<u16>().is_ok_and(|n| n <= 255))
}

fn ip_valida(s: &str) -> bool {
    ipv4_valida(s) || (s.contains(':') && s.parse::<std::net::Ipv6Addr>().is_ok())
}

/// "192.168.0.50/24" → (ip, prefijo).
pub(crate) fn cidr(s: &str) -> Option<(&str, u8)> {
    let (ip, p) = s.split_once('/')?;
    let p: u8 = p.parse().ok()?;
    (ipv4_valida(ip) && (1..=32).contains(&p)).then_some((ip, p))
}

fn numero(ip: &str) -> u32 {
    ip.split('.').fold(0, |a, x| (a << 8) | x.parse::<u32>().unwrap_or(0))
}

fn misma_red(a: &str, b: &str, prefijo: u8) -> bool {
    let m = if prefijo == 0 { 0 } else { u32::MAX << (32 - prefijo) };
    numero(a) & m == numero(b) & m
}

fn interfaz_de(n: &str, t: &str) -> bool {
    !n.is_empty() && n.len() <= 15 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.') && Path::new(&format!("/sys/class/net/{n}")).exists() && tipo(n) == t
}

/// Nombre de red wifi: 1 a 32 bytes, sin caracteres de control.
pub(crate) fn ssid_valido(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && !s.chars().any(|c| c.is_control())
}

/// Clave WPA: vacía (red abierta) o de 8 a 63 caracteres ASCII imprimibles.
pub(crate) fn clave_wifi_valida(s: &str) -> bool {
    s.is_empty() || ((8..=63).contains(&s.len()) && s.chars().all(|c| (' '..='~').contains(&c)))
}

/// Cadena YAML entre comillas dobles.
fn comillas(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Métrica de la ruta por defecto: netplan da 100 al cable y 600 al wifi; con «wifi primero», 50 para pasar delante.
fn metrica_wifi(c: &Value) -> u32 {
    if c["prioridad"] == "wifi" { 50 } else { 600 }
}

fn yaml_red(estado: &Value) -> String {
    let mut s = String::from("# Lo escribe Crewdeck (panel > Red). No editar a mano: se reescribe en cada cambio.\nnetwork:\n  version: 2\n");
    for (seccion, wifi) in [("ethernets", false), ("wifis", true)] {
        let ifs: Vec<(&String, &Value)> = estado.as_object().into_iter().flatten().filter(|(_, c)| (c["tipo"] == "wifi") == wifi).collect();
        if ifs.is_empty() {
            continue;
        }
        s.push_str(&format!("  {seccion}:\n"));
        for (n, c) in ifs {
            s.push_str(&format!("    {n}:\n"));
            let metrica = wifi.then(|| metrica_wifi(c));
            if c["modo"] == "fija" {
                s.push_str(&format!("      dhcp4: false\n      addresses: [\"{}\"]\n", c["direccion"].as_str().unwrap_or("")));
                if let Some(g) = c["puerta_enlace"].as_str().filter(|g| !g.is_empty()) {
                    s.push_str(&format!("      routes:\n        - to: default\n          via: \"{g}\"\n"));
                    if let Some(m) = metrica {
                        s.push_str(&format!("          metric: {m}\n"));
                    }
                }
            } else {
                s.push_str("      dhcp4: true\n");
            }
            let dns: Vec<String> = c["dns"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).map(|x| format!("\"{x}\"")).collect();
            if !dns.is_empty() {
                s.push_str(&format!("      nameservers:\n        addresses: [{}]\n", dns.join(", ")));
            }
            if c["modo"] != "fija" && (!dns.is_empty() || metrica.is_some()) {
                // networkd exige el mismo use-dns en DHCPv4 y DHCPv6.
                let mut o = String::new();
                if !dns.is_empty() {
                    o.push_str("        use-dns: false\n");
                }
                if let Some(m) = metrica {
                    o.push_str(&format!("        route-metric: {m}\n"));
                }
                s.push_str(&format!("      dhcp4-overrides:\n{o}      dhcp6-overrides:\n{o}"));
            }
            if wifi {
                let ssid = c["ssid"].as_str().unwrap_or("");
                s.push_str(&format!("      access-points:\n        {}:\n", comillas(ssid)));
                match c["clave"].as_str().filter(|k| !k.is_empty()) {
                    Some(k) => s.push_str(&format!("          password: {}\n", comillas(k))),
                    None => s.push_str("          {}\n"),
                }
            }
        }
    }
    s
}

/// Escribe un archivo solo para root (0600 desde que nace, sin seguir enlaces) por un temporal y `rename`.
fn escribir_600(ruta: &str, texto: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = format!("{ruta}.nuevo");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(crate::dispositivos::O_NOFOLLOW).open(&tmp).map_err(|e| e.to_string())?;
    f.write_all(texto.as_bytes()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, ruta).map_err(|e| e.to_string())
}

fn escribir_red(estado: Option<&str>, yaml: Option<&str>) -> Result<(), String> {
    match estado {
        Some(t) => {
            // Puede llevar la clave del wifi: solo root.
            escribir_600(ESTADO_RED, t)?
        }
        None => {
            let _ = std::fs::remove_file(ESTADO_RED);
        }
    }
    match yaml {
        Some(t) => {
            escribir_600(NETPLAN_CREWDECK, t)
        }
        None => {
            let _ = std::fs::remove_file(NETPLAN_CREWDECK);
            Ok(())
        }
    }
}

fn aplicar_netplan() -> Result<(), String> {
    crate::ayudante::orden("netplan", &["generate"], None)?;
    crate::ayudante::orden("netplan", &["apply"], None).map(|_| ())
}

fn deshacer(p: &Pendiente) -> Result<(), String> {
    escribir_red(p.anterior_estado.as_deref(), p.anterior_yaml.as_deref())?;
    let r = aplicar_netplan();
    let _ = std::fs::remove_file(MARCA_PENDIENTE);
    r
}

/// Al arrancar el ayudante: un cambio de red que quedó sin confirmar (reinicio en plena cuenta atrás) se deshace.
pub fn deshacer_si_quedo_pendiente() -> Option<String> {
    let m: Value = serde_json::from_str(&std::fs::read_to_string(MARCA_PENDIENTE).ok()?).ok()?;
    let p = Pendiente {
        token: String::new(),
        interfaz: m["interfaz"].as_str().unwrap_or("").to_string(),
        hasta: std::time::Instant::now(),
        anterior_estado: m["anterior_estado"].as_str().map(String::from),
        anterior_yaml: m["anterior_yaml"].as_str().map(String::from),
    };
    Some(match deshacer(&p) {
        Ok(()) => format!("se deshizo un cambio de red de {} que no se confirmó", p.interfaz),
        Err(e) => format!("no se pudo deshacer el cambio de red sin confirmar de {}: {e}", p.interfaz),
    })
}

pub(crate) fn token() -> String {
    use rand::RngCore;
    let mut b = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut b);
    hex::encode(b)
}

pub(crate) fn iguales(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |x, (p, q)| x | (p ^ q)) == 0
}

pub fn atender_root(accion: &str, a: &Value) -> Result<Value, String> {
    match accion {
        "red_probar" => {
            if !Path::new("/usr/sbin/netplan").exists() {
                return Err("Este equipo no usa netplan: cambiar la red desde el panel aún no está disponible aquí".into());
            }
            if std::process::Command::new("systemctl").args(["is-active", "--quiet", "NetworkManager"]).status().is_ok_and(|s| s.success()) {
                return Err("Este equipo usa NetworkManager: cambiar la red desde el panel aún no está disponible aquí".into());
            }
            let n = a["interfaz"].as_str().unwrap_or("");
            let wifi = interfaz_de(n, "wifi");
            if !wifi && !interfaz_de(n, "cable") {
                return Err("Interfaz no válida (de cable o wifi)".into());
            }
            if wifi && !Path::new("/usr/sbin/wpa_supplicant").exists() && !Path::new("/sbin/wpa_supplicant").exists() {
                return Err("Falta wpa_supplicant para el wifi: instálalo con «sudo apt install wpasupplicant»".into());
            }
            let modo = a["modo"].as_str().unwrap_or("");
            let dns: Vec<String> = a["dns"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(|s| s.trim().to_string())).filter(|s| !s.is_empty()).collect();
            if dns.len() > 3 || dns.iter().any(|d| !ip_valida(d)) {
                return Err("DNS no válidos (hasta 3 direcciones IP)".into());
            }
            let mut cfg = json!({ "modo": modo, "dns": dns });
            if wifi && modo != "quitar" {
                let ssid = a["ssid"].as_str().unwrap_or("");
                let clave = a["clave"].as_str().unwrap_or("");
                if !ssid_valido(ssid) {
                    return Err("Nombre de red wifi no válido".into());
                }
                if !clave_wifi_valida(clave) {
                    return Err("La contraseña del wifi debe tener de 8 a 63 caracteres (o ninguna si la red es abierta)".into());
                }
                let prioridad = if a["prioridad"] == "wifi" { "wifi" } else { "cable" };
                cfg = json!({ "tipo": "wifi", "modo": modo, "dns": dns, "ssid": ssid, "clave": clave, "prioridad": prioridad });
            }
            match modo {
                "dhcp" => {}
                "quitar" if wifi => {}
                "fija" => {
                    let d = a["direccion"].as_str().unwrap_or("");
                    let Some((ip, pref)) = cidr(d) else { return Err("Dirección no válida: escribe IP/prefijo, p. ej. 192.168.0.50/24".into()) };
                    let g = a["puerta_enlace"].as_str().unwrap_or("");
                    if !g.is_empty() && (!ipv4_valida(g) || !misma_red(ip, g, pref) || g == ip) {
                        return Err("La puerta de enlace debe ser otra IP de la misma red".into());
                    }
                    cfg["direccion"] = json!(d);
                    cfg["puerta_enlace"] = json!(g);
                }
                _ => return Err("Modo no válido".into()),
            }
            let mut g = PENDIENTE.lock().unwrap_or_else(|x| x.into_inner());
            if g.is_some() {
                return Err("Ya hay un cambio de red esperando confirmación".into());
            }
            let anterior_estado = std::fs::read_to_string(ESTADO_RED).ok();
            let anterior_yaml = std::fs::read_to_string(NETPLAN_CREWDECK).ok();
            let mut estado: Value = anterior_estado.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(json!({}));
            // DHCP sin DNS propios = lo del sistema: se quita la interfaz de lo de Crewdeck (en wifi, «quitar» olvida la red).
            if (modo == "dhcp" && dns.is_empty() && !wifi) || modo == "quitar" {
                if let Some(m) = estado.as_object_mut() {
                    m.remove(n);
                }
            } else {
                estado[n] = cfg;
            }
            let vacio = estado.as_object().is_none_or(|m| m.is_empty());
            let texto_estado = estado.to_string();
            let yaml = yaml_red(&estado);
            escribir_red((!vacio).then_some(texto_estado.as_str()), (!vacio).then_some(yaml.as_str()))?;
            let p = Pendiente { token: token(), interfaz: n.to_string(), hasta: std::time::Instant::now() + Duration::from_secs(SEGUNDOS_CONFIRMAR + RETRASO), anterior_estado, anterior_yaml };
            // Se valida ya (si falla, nada cambió)…
            if let Err(m) = crate::ayudante::orden("netplan", &["generate"], None) {
                let _ = escribir_red(p.anterior_estado.as_deref(), p.anterior_yaml.as_deref());
                return Err(format!("netplan no aceptó el cambio (se dejó como estaba): {m}"));
            }
            let marca = json!({ "interfaz": p.interfaz, "anterior_estado": p.anterior_estado, "anterior_yaml": p.anterior_yaml });
            // Lleva el estado anterior, que puede tener la clave del wifi: solo root (auditoría 2026-12).
            if let Err(e) = escribir_600(MARCA_PENDIENTE, &marca.to_string()) {
                let _ = escribir_red(p.anterior_estado.as_deref(), p.anterior_yaml.as_deref());
                return Err(format!("No se pudo preparar la vuelta atrás: {e}"));
            }
            let t = p.token.clone();
            *g = Some(p);
            drop(g);
            let esperado = t.clone();
            let con_dhcp = modo == "dhcp";
            let interfaz = n.to_string();
            std::thread::spawn(move || {
                // …y se aplica unos segundos después: así la respuesta con el token llega antes de que cambie la IP.
                std::thread::sleep(Duration::from_secs(RETRASO));
                if let Err(m) = crate::ayudante::orden("netplan", &["apply"], None) {
                    eprintln!("Red: netplan apply falló ({m}); se deshace");
                    if let Some(p) = PENDIENTE.lock().unwrap_or_else(|x| x.into_inner()).take() {
                        let _ = deshacer(&p);
                    }
                    return;
                }
                // Con DHCP el navegador no sabe la dirección nueva y no puede confirmar desde ella: vale con que la interfaz
                // reciba una concesión (dirección «dynamic») y quede con ruta por defecto («routable» en networkd).
                let mut esperado_ya = 0;
                if con_dhcp {
                    for i in 0..(SEGUNDOS_CONFIRMAR / 2 - 2) {
                        std::thread::sleep(Duration::from_secs(2));
                        esperado_ya = (i + 1) * 2;
                        if let Some(ip) = dhcp_listo(&interfaz) {
                            let mut g = PENDIENTE.lock().unwrap_or_else(|x| x.into_inner());
                            if g.as_ref().is_some_and(|p| p.token == esperado) {
                                *g = None;
                                let _ = std::fs::remove_file(MARCA_PENDIENTE);
                                eprintln!("Red: {interfaz} recibió {ip} por DHCP; cambio confirmado solo");
                            }
                            return;
                        }
                    }
                }
                // Cuenta atrás: si nadie confirma, vuelve lo de antes.
                std::thread::sleep(Duration::from_secs(SEGUNDOS_CONFIRMAR.saturating_sub(esperado_ya)));
                let mut g = PENDIENTE.lock().unwrap_or_else(|x| x.into_inner());
                if g.as_ref().is_some_and(|p| p.token == esperado) {
                    if let Some(p) = g.take() {
                        match deshacer(&p) {
                            Ok(()) => eprintln!("Red: nadie confirmó en {SEGUNDOS_CONFIRMAR} s; se volvió a la configuración anterior de {}", p.interfaz),
                            Err(m) => eprintln!("Red: no se pudo deshacer el cambio de {}: {m}", p.interfaz),
                        }
                    }
                }
            });
            Ok(json!({ "token": t, "segundos": SEGUNDOS_CONFIRMAR, "aplica_en": RETRASO, "interfaz": n }))
        }
        "red_confirmar" => {
            let t = a["token"].as_str().unwrap_or("");
            let mut g = PENDIENTE.lock().unwrap_or_else(|x| x.into_inner());
            match g.as_ref() {
                Some(p) if iguales(&p.token, t) && std::time::Instant::now() < p.hasta => {
                    let n = p.interfaz.clone();
                    *g = None;
                    let _ = std::fs::remove_file(MARCA_PENDIENTE);
                    Ok(json!({ "confirmado": true, "interfaz": n }))
                }
                _ => Err("No hay ningún cambio de red esperando esa confirmación (¿pasaron los 60 s?)".into()),
            }
        }
        "red_deshacer" => {
            let mut g = PENDIENTE.lock().unwrap_or_else(|x| x.into_inner());
            let p = g.take().ok_or("No hay ningún cambio de red pendiente")?;
            deshacer(&p)?;
            Ok(json!({ "deshecho": true, "interfaz": p.interfaz }))
        }
        "red_wifi_buscar" => {
            let n = a["interfaz"].as_str().unwrap_or("");
            if !interfaz_de(n, "wifi") {
                return Err("No es una interfaz wifi".into());
            }
            if !Path::new("/usr/sbin/iw").exists() && !Path::new("/sbin/iw").exists() {
                return Err("Falta iw para buscar redes: instálalo con «sudo apt install iw»".into());
            }
            let _ = crate::ayudante::orden("ip", &["link", "set", n, "up"], None);
            // Si wpa_supplicant está buscando a la vez, «busy»: se reintenta y, si no, se usa lo último visto.
            let mut s = Err(String::new());
            for _ in 0..3 {
                s = crate::ayudante::orden("iw", &["dev", n, "scan"], None);
                if s.is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_secs(2));
            }
            let s = s.or_else(|_| crate::ayudante::orden("iw", &["dev", n, "scan", "dump"], None))?;
            let conectada = crate::ayudante::orden("iw", &["dev", n, "link"], None).ok().and_then(|l| ssid_conectado(&l));
            Ok(json!({ "redes": analizar_scan(&s, conectada.as_deref()), "conectada": conectada }))
        }
        "red_wifi_estado" => {
            // Lo que guardó Crewdeck para cada wifi, sin la clave.
            let estado: Value = std::fs::read_to_string(ESTADO_RED).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(json!({}));
            let mut r = serde_json::Map::new();
            for (n, c) in estado.as_object().into_iter().flatten().filter(|(_, c)| c["tipo"] == "wifi") {
                r.insert(n.clone(), json!({ "ssid": c["ssid"], "prioridad": c["prioridad"], "modo": c["modo"], "con_clave": c["clave"].as_str().is_some_and(|k| !k.is_empty()) }));
            }
            Ok(Value::Object(r))
        }
        "red_pendiente" => {
            let g = PENDIENTE.lock().unwrap_or_else(|x| x.into_inner());
            Ok(match g.as_ref() {
                Some(p) => json!({ "interfaz": p.interfaz, "quedan": p.hasta.saturating_duration_since(std::time::Instant::now()).as_secs() }),
                None => Value::Null,
            })
        }
        "red_nombre" => {
            let n = a["nombre"].as_str().unwrap_or("");
            if !nombre_equipo_valido(n) {
                return Err("Nombre no válido: letras minúsculas, números y guiones (hasta 63), sin empezar ni acabar en guion".into());
            }
            let antes = crate::sistema::nombre_equipo();
            crate::ayudante::orden("hostnamectl", &["set-hostname", n], None)?;
            // Que el propio equipo resuelva su nombre nuevo (línea 127.0.1.1 de Debian/Ubuntu).
            let hosts = std::fs::read_to_string("/etc/hosts").unwrap_or_default();
            let mut cambiado = false;
            let mut nuevo: Vec<String> = hosts
                .lines()
                .map(|l| {
                    if l.starts_with("127.0.1.1") {
                        cambiado = true;
                        format!("127.0.1.1\t{n}")
                    } else {
                        l.to_string()
                    }
                })
                .collect();
            if !cambiado {
                nuevo.push(format!("127.0.1.1\t{n}"));
            }
            std::fs::write("/etc/hosts", nuevo.join("\n") + "\n").map_err(|e| e.to_string())?;
            Ok(json!({ "nombre": n, "antes": antes }))
        }
        _ => Err("Acción desconocida".into()),
    }
}

/// SSID de `iw dev X link` (o None si no está conectada).
fn ssid_conectado(s: &str) -> Option<String> {
    s.lines().find_map(|l| l.trim().strip_prefix("SSID: ")).map(|x| x.to_string())
}

/// Redes de `iw dev X scan`: una por nombre (la de mejor señal), de más a menos señal. Sin las ocultas.
pub(crate) fn analizar_scan(s: &str, conectada: Option<&str>) -> Vec<Value> {
    let mut redes: Vec<(String, f64, bool, u64)> = vec![];
    let mut actual: Option<(String, f64, bool, u64)> = None;
    for l in s.lines() {
        if l.starts_with("BSS ") {
            if let Some(r) = actual.take() {
                redes.push(r);
            }
            actual = Some((String::new(), -100.0, false, 0));
            continue;
        }
        let Some(r) = actual.as_mut() else { continue };
        let t = l.trim();
        if let Some(x) = t.strip_prefix("signal: ") {
            r.1 = x.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(-100.0);
        } else if let Some(x) = t.strip_prefix("SSID: ") {
            r.0 = x.to_string();
        } else if t.starts_with("RSN:") || t.starts_with("WPA:") {
            r.2 = true;
        } else if let Some(x) = t.strip_prefix("freq: ") {
            r.3 = x.split('.').next().and_then(|v| v.parse().ok()).unwrap_or(0);
        }
    }
    if let Some(r) = actual {
        redes.push(r);
    }
    let mut mejor: BTreeMap<String, (f64, bool, u64)> = BTreeMap::new();
    for (ssid, senal, segura, freq) in redes {
        if ssid.is_empty() || ssid.starts_with("\\x00") {
            continue;
        }
        let e = mejor.entry(ssid).or_insert((senal, segura, freq));
        if senal > e.0 {
            *e = (senal, segura, freq);
        }
    }
    let mut v: Vec<Value> = mejor
        .into_iter()
        .map(|(ssid, (senal, segura, freq))| {
            // -90 dBm → 0 %, -30 dBm → 100 %.
            let calidad = (((senal + 90.0) / 60.0) * 100.0).clamp(0.0, 100.0).round() as u8;
            json!({ "ssid": ssid, "senal_dbm": senal, "calidad": calidad, "segura": segura, "banda": if freq >= 5000 { "5 GHz" } else { "2,4 GHz" }, "conectada": conectada == Some(ssid.as_str()) })
        })
        .collect();
    v.sort_by(|a, b| b["senal_dbm"].as_f64().partial_cmp(&a["senal_dbm"].as_f64()).unwrap_or(std::cmp::Ordering::Equal));
    v
}

/// La IPv4 recibida por DHCP si la interfaz ya tiene concesión y ruta por defecto.
fn dhcp_listo(n: &str) -> Option<String> {
    let addr = crate::ayudante::orden("ip", &["-4", "-o", "addr", "show", "dev", n], None).ok()?;
    let ip = addr.lines().find(|l| l.contains(" dynamic"))?.split_whitespace().skip_while(|x| *x != "inet").nth(1)?.to_string();
    let lista = crate::ayudante::orden("networkctl", &["list", "--no-legend", "--no-pager"], None).ok()?;
    lista.lines().any(|l| l.split_whitespace().nth(1) == Some(n) && l.contains("routable")).then_some(ip)
}

pub fn nombre_equipo_valido(n: &str) -> bool {
    (1..=63).contains(&n.len()) && !n.starts_with('-') && !n.ends_with('-') && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

// ---------- Lado del núcleo (API) ----------

#[derive(serde::Deserialize)]
pub struct Cambio {
    interfaz: String,
    modo: String,
    #[serde(default)]
    direccion: String,
    #[serde(default)]
    puerta_enlace: String,
    #[serde(default)]
    dns: Vec<String>,
    #[serde(default)]
    ssid: String,
    #[serde(default)]
    clave: String,
    #[serde(default)]
    prioridad: String,
    mi_contrasena: String,
}

/// Aplica un cambio de red con cuenta atrás. Hay que confirmarlo desde la dirección nueva (`confirmar_en`).
pub async fn cambiar(State(e): State<Estado>, axum::extract::ConnectInfo(dir): axum::extract::ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Json(p): Json<Cambio>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let r = crate::ayudante::pedir("red_probar", json!({ "interfaz": p.interfaz, "modo": p.modo, "direccion": p.direccion, "puerta_enlace": p.puerta_enlace, "dns": p.dns, "ssid": p.ssid, "clave": p.clave, "prioridad": p.prioridad }), Duration::from_secs(90))
        .await
        .map_err(|m| error(if m.contains("no está en marcha") { StatusCode::SERVICE_UNAVAILABLE } else { StatusCode::BAD_REQUEST }, &m))?;
    let token = r["token"].as_str().unwrap_or("");
    // Con IP fija nueva, se confirma desde ella; con DHCP no se sabe cuál dará el router: desde donde se pueda.
    let ip = if p.modo == "fija" { p.direccion.split('/').next().map(String::from) } else { None };
    let confirmar_en = ip.as_ref().map(|ip| format!("http://{ip}:{}/#/red/confirmar/{token}", e.0.config.puerto));
    Ok(Json(json!({ "token": token, "segundos": r["segundos"], "aplica_en": r["aplica_en"], "interfaz": r["interfaz"], "nueva_ip": ip, "confirmar_en": confirmar_en })))
}

#[derive(serde::Deserialize)]
pub struct Confirmar {
    token: String,
}

/// Sin sesión a propósito: desde la dirección nueva el navegador aún no tiene sesión (las cookies van por dirección).
/// Basta el token de un solo uso (48 caracteres al azar) y que la petición haya llegado: eso prueba que la red funciona.
pub async fn confirmar(Json(p): Json<Confirmar>) -> R<Json<Value>> {
    if p.token.len() != 48 || !p.token.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(error(StatusCode::BAD_REQUEST, "Confirmación no válida"));
    }
    crate::ayudante::pedir("red_confirmar", json!({ "token": p.token }), Duration::from_secs(10)).await.map(Json).map_err(|m| error(StatusCode::GONE, &m))
}

/// Redes wifi a la vista desde una interfaz.
pub async fn buscar_wifi(State(e): State<Estado>, h: HeaderMap, axum::extract::Path(n): axum::extract::Path<String>) -> R<Json<Value>> {
    admin(&e, &h)?;
    crate::ayudante::pedir("red_wifi_buscar", json!({ "interfaz": n }), Duration::from_secs(40))
        .await
        .map(Json)
        .map_err(|m| error(if m.contains("no está en marcha") { StatusCode::SERVICE_UNAVAILABLE } else { StatusCode::BAD_REQUEST }, &m))
}

pub async fn deshacer_ya(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    crate::ayudante::pedir("red_deshacer", json!({}), Duration::from_secs(90)).await.map(Json).map_err(|m| error(StatusCode::CONFLICT, &m))
}

#[derive(serde::Deserialize)]
pub struct Nombre {
    nombre: String,
    mi_contrasena: String,
}

pub async fn cambiar_nombre(State(e): State<Estado>, axum::extract::ConnectInfo(dir): axum::extract::ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Json(p): Json<Nombre>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let n = p.nombre.trim().to_lowercase();
    if !nombre_equipo_valido(&n) {
        return Err(error(StatusCode::BAD_REQUEST, "Nombre no válido: letras minúsculas, números y guiones (hasta 63), sin empezar ni acabar en guion"));
    }
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    crate::ayudante::pedir("red_nombre", json!({ "nombre": n }), Duration::from_secs(30)).await.map(Json).map_err(|m| error(StatusCode::BAD_REQUEST, &m))
}

#[cfg(test)]
mod pruebas_cambiar {
    use super::*;

    #[test]
    fn validaciones() {
        assert!(ipv4_valida("192.168.0.1") && !ipv4_valida("256.1.1.1") && !ipv4_valida("1.2.3") && !ipv4_valida("a.b.c.d"));
        assert_eq!(cidr("192.168.0.50/24"), Some(("192.168.0.50", 24)));
        assert!(cidr("192.168.0.50").is_none() && cidr("192.168.0.50/33").is_none());
        assert!(misma_red("192.168.0.50", "192.168.0.1", 24) && !misma_red("192.168.0.50", "192.168.1.1", 24));
        assert!(nombre_equipo_valido("servidor-casa") && !nombre_equipo_valido("-x") && !nombre_equipo_valido("Casa") && !nombre_equipo_valido("a b"));
        assert!(ip_valida("2001:db8::1") && ip_valida("1.1.1.1") && !ip_valida("x"));
    }

    #[test]
    fn yaml() {
        let y = yaml_red(&json!({ "enp1s0": { "modo": "fija", "direccion": "192.168.0.50/24", "puerta_enlace": "192.168.0.1", "dns": ["1.1.1.1"] } }));
        assert!(y.contains("dhcp4: false") && y.contains("\"192.168.0.50/24\"") && y.contains("via: \"192.168.0.1\"") && y.contains("[\"1.1.1.1\"]"));
        let d = yaml_red(&json!({ "enp1s0": { "modo": "dhcp", "dns": ["9.9.9.9"] } }));
        assert!(d.contains("dhcp4: true") && d.contains("dhcp4-overrides") && d.contains("dhcp6-overrides"));
        assert!(iguales("abc", "abc") && !iguales("abc", "abd") && !iguales("ab", "abc"));
    }

    #[test]
    fn wifi() {
        let y = yaml_red(&json!({
            "enp1s0": { "modo": "dhcp", "dns": ["1.1.1.1"] },
            "wlan0": { "tipo": "wifi", "modo": "dhcp", "dns": [], "ssid": "Casa \"Pepe\"", "clave": "clave\\larga1", "prioridad": "cable" }
        }));
        assert!(y.contains("  ethernets:\n    enp1s0:") && y.contains("  wifis:\n    wlan0:"));
        assert!(y.contains("route-metric: 600") && y.contains("access-points:\n        \"Casa \\\"Pepe\\\"\":\n          password: \"clave\\\\larga1\""));
        let abierta = yaml_red(&json!({ "wlan0": { "tipo": "wifi", "modo": "dhcp", "ssid": "Libre", "clave": "", "prioridad": "wifi" } }));
        assert!(abierta.contains("\"Libre\":\n          {}") && abierta.contains("route-metric: 50") && !abierta.contains("ethernets"));
        assert!(ssid_valido("Mi casa") && !ssid_valido("") && !ssid_valido(&"x".repeat(33)) && !ssid_valido("a\nb"));
        assert!(clave_wifi_valida("") && clave_wifi_valida("12345678") && !clave_wifi_valida("corta") && !clave_wifi_valida("ñññññññññ"));
        let scan = "BSS 02:00:00:00:01:00(on wlan0)\n\tfreq: 2437.0\n\tsignal: -30.00 dBm\n\tSSID: CasaPrueba\n\tRSN:\t * Version: 1\n\
                    BSS 02:00:00:00:02:00(on wlan0)\n\tfreq: 5180.0\n\tsignal: -70.00 dBm\n\tSSID: Vecino\n\
                    BSS 02:00:00:00:03:00(on wlan0)\n\tfreq: 2412.0\n\tsignal: -80.00 dBm\n\tSSID: CasaPrueba\n\tRSN:\n\
                    BSS 02:00:00:00:04:00(on wlan0)\n\tsignal: -50.00 dBm\n\tSSID: \n";
        let r = analizar_scan(scan, Some("CasaPrueba"));
        assert_eq!(r.len(), 2);
        assert_eq!(r[0]["ssid"], "CasaPrueba");
        assert!(r[0]["segura"] == true && r[0]["conectada"] == true && r[0]["calidad"] == 100 && r[0]["banda"] == "2,4 GHz");
        assert!(r[1]["segura"] == false && r[1]["banda"] == "5 GHz" && r[1]["calidad"] == 33);
    }
}
