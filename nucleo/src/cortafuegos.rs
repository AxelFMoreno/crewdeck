//! Cortafuegos sencillo con ufw (diseño §5.21): ver y cambiar reglas de entrada, activarlo con cuenta atrás.
//! Lo que toca ufw lo hace el ayudante (root); aquí, las rutas de la API.

use crate::api::{admin, error, Estado, R};
use axum::extract::{Path as Ruta, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

const UFW: &str = "/usr/sbin/ufw";
const SEGUNDOS: u64 = 60;
/// Si el ayudante o el equipo se reinician con la activación sin confirmar, al arrancar se apaga.
const MARCA: &str = "/etc/crewdeck/cortafuegos-pendiente";
const AVISO_DOCKER: &str = "Los puertos que publican las apps de Docker no pasan por este cortafuegos: Docker los abre por su cuenta. Para cerrar uno, quítalo de la app.";

struct Pendiente {
    token: String,
}
static PENDIENTE: std::sync::Mutex<Option<Pendiente>> = std::sync::Mutex::new(None);

// ---------- Leer reglas ----------

/// Una línea de `ufw show added` («ufw allow from X to any port 22 proto tcp comment '…'»).
pub(crate) fn analizar_regla(l: &str) -> Option<Value> {
    let resto = l.trim().strip_prefix("ufw ")?;
    let (sin_nota, nota) = match resto.split_once(" comment '") {
        Some((a, n)) => (a.trim(), Some(n.trim_end_matches('\'').to_string())),
        None => (resto.trim(), None),
    };
    let t: Vec<&str> = sin_nota.split_whitespace().collect();
    let accion = *t.first()?;
    let mut r = json!({ "texto": sin_nota, "accion": accion, "nota": nota, "puerto": null, "proto": null, "desde": null });
    if t.len() == 2 {
        // «allow 8080/tcp», «allow 53», «allow OpenSSH»
        let (p, proto) = t[1].split_once('/').map(|(a, b)| (a, Some(b))).unwrap_or((t[1], None));
        r["puerto"] = json!(p);
        r["proto"] = json!(proto);
    } else if t.get(1) == Some(&"from") || t.get(1) == Some(&"proto") {
        let d = t.iter().position(|x| *x == "from").and_then(|i| t.get(i + 1)).filter(|x| **x != "any");
        r["desde"] = json!(d);
        if let Some(i) = t.iter().position(|x| *x == "port") {
            r["puerto"] = json!(t.get(i + 1));
        }
        if let Some(i) = t.iter().position(|x| *x == "proto") {
            r["proto"] = json!(t.get(i + 1));
        }
    }
    Some(r)
}

fn reglas_root() -> Result<Vec<Value>, String> {
    let s = crate::ayudante::orden(UFW, &["show", "added"], None)?;
    Ok(s.lines().filter_map(analizar_regla).collect())
}

fn activo_root() -> Result<(bool, String), String> {
    let s = crate::ayudante::orden(UFW, &["status", "verbose"], None)?;
    let activo = s.lines().any(|l| l.trim() == "Status: active");
    let por_defecto = s.lines().find_map(|l| l.strip_prefix("Default: ")).unwrap_or("").to_string();
    Ok((activo, por_defecto))
}

/// ¿Alguna regla deja entrar a este puerto TCP desde cualquier sitio?
/// Abre `pa+1 … pa+PUERTOS` (las apps de «Mis apps», cada una en su puerto) si aún no lo está. Some(regla) si la puso.
fn abrir_apps(reglas: &[Value], pa: u16) -> Result<Option<String>, String> {
    let (a, b) = (pa.checked_add(1).ok_or("Puerto no válido")?, pa.checked_add(crate::intermediario::PUERTOS).ok_or("Puerto no válido")?);
    if (a..=b).all(|p| abre_desde_todo(reglas, p)) {
        return Ok(None);
    }
    let r = format!("{a}:{b}/tcp");
    crate::ayudante::orden(UFW, &["allow", &r, "comment", "Crewdeck: Mis apps (una por puerto)"], None)?;
    Ok(Some(r))
}

fn abre_desde_todo(reglas: &[Value], puerto: u16) -> bool {
    reglas.iter().any(|r| {
        r["accion"] == "allow"
            && r["desde"].is_null()
            && r["proto"].as_str().is_none_or(|p| p == "tcp")
            && r["puerto"].as_str().is_some_and(|p| incluye(p, puerto))
    })
}

/// «8080», «6000:6010» o «139,445» ¿incluye este puerto?
fn incluye(p: &str, puerto: u16) -> bool {
    p.split(',').any(|p| match p.split_once(':') {
        Some((a, b)) => a.parse::<u16>().is_ok_and(|a| a <= puerto) && b.parse::<u16>().is_ok_and(|b| puerto <= b),
        None => p.parse::<u16>().ok() == Some(puerto),
    })
}

// ---------- Validar una regla nueva ----------

fn puerto_valido(p: &str) -> bool {
    let n = |x: &str| x.len() <= 5 && x.chars().all(|c| c.is_ascii_digit()) && x.parse::<u32>().is_ok_and(|v| (1..=65535).contains(&v));
    match p.split_once(':') {
        Some((a, b)) => n(a) && n(b) && a.parse::<u32>().unwrap_or(0) < b.parse::<u32>().unwrap_or(0),
        None => n(p),
    }
}

fn nota_valida(n: &str) -> bool {
    n.chars().count() <= 40 && n.chars().all(|c| c.is_alphanumeric() || " .-_".contains(c))
}

/// Argumentos de ufw para una regla (sin «ufw»), o el motivo por el que no vale.
pub(crate) fn argumentos(a: &Value) -> Result<Vec<String>, String> {
    let accion = match a["accion"].as_str() {
        Some("allow") => "allow",
        Some("deny") => "deny",
        _ => return Err("La acción debe ser «allow» (permitir) o «deny» (bloquear)".into()),
    };
    let puerto = a["puerto"].as_str().unwrap_or("").trim();
    if !puerto_valido(puerto) {
        return Err("Puerto no válido: un número de 1 a 65535 o un rango como 6000:6010".into());
    }
    let proto = a["proto"].as_str().unwrap_or("tcp");
    if !["tcp", "udp", "ambos"].contains(&proto) {
        return Err("Protocolo no válido: tcp, udp o ambos".into());
    }
    if proto == "ambos" && puerto.contains(':') {
        return Err("Un rango de puertos necesita tcp o udp".into());
    }
    let desde = a["desde"].as_str().unwrap_or("").trim();
    if !desde.is_empty() && !crate::red::ipv4_valida(desde) && crate::red::cidr(desde).is_none() {
        return Err("«Desde» no válido: una IPv4 (192.168.0.20) o una red (192.168.0.0/24)".into());
    }
    let nota = a["nota"].as_str().unwrap_or("").trim();
    if !nota_valida(nota) {
        return Err("La nota admite hasta 40 letras, números, espacios y . - _".into());
    }
    let mut v: Vec<String> = vec![accion.into()];
    if desde.is_empty() {
        v.push(if proto == "ambos" { puerto.to_string() } else { format!("{puerto}/{proto}") });
    } else {
        v.extend(["from".into(), desde.into(), "to".into(), "any".into(), "port".into(), puerto.into()]);
        if proto != "ambos" {
            v.extend(["proto".into(), proto.into()]);
        }
    }
    v.extend(["comment".into(), if nota.is_empty() { "Crewdeck".into() } else { format!("Crewdeck: {nota}") }]);
    Ok(v)
}

// ---------- Acciones del ayudante (root) ----------

/// Puertos de SMB (Samba) y de wsdd2 (que el equipo salga en «Red» de Windows).
const SMB: [(&str, &str); 4] = [("139,445", "tcp"), ("137,138", "udp"), ("3702,5355", "tcp"), ("3702,5355", "udp")];

fn smb_en_marcha() -> bool {
    std::process::Command::new("systemctl").args(["is-active", "--quiet", "smbd"]).status().is_ok_and(|s| s.success())
}

/// Abre SMB si no está ya (comentario «Crewdeck: SMB»). Devuelve si puso algo.
fn abrir_smb(reglas: &[Value]) -> Result<bool, String> {
    if reglas.iter().any(|r| r["nota"] == "Crewdeck: SMB") {
        return Ok(false);
    }
    for (p, proto) in SMB {
        crate::ayudante::orden(UFW, &["allow", "proto", proto, "from", "any", "to", "any", "port", p, "comment", "Crewdeck: SMB"], None)?;
    }
    Ok(true)
}

/// Al empezar a compartir con el cortafuegos ya activo.
pub fn abrir_smb_si_activo() {
    if Path::new(UFW).exists() && activo_root().is_ok_and(|(a, _)| a) {
        match reglas_root().and_then(|r| abrir_smb(&r)) {
            Ok(true) => eprintln!("Cortafuegos: abiertos los puertos de SMB (hay carpetas compartidas)"),
            Ok(false) => {}
            Err(e) => eprintln!("Cortafuegos: no se pudieron abrir los puertos de SMB: {e}"),
        }
    }
}

/// NFS (encargo 55b): con carpetas por NFS y el cortafuegos activo, abre 2049/tcp (comentario «Crewdeck: NFS»).
/// Desde cualquier origen, como SMB: quién entra lo decide la red de cada carpeta en /etc/exports.
pub fn abrir_nfs_si_activo() {
    if Path::new(UFW).exists() && activo_root().is_ok_and(|(a, _)| a) {
        let hay = reglas_root().is_ok_and(|r| r.iter().any(|x| x["nota"] == "Crewdeck: NFS"));
        if !hay {
            match crate::ayudante::orden(UFW, &["allow", "proto", "tcp", "from", "any", "to", "any", "port", "2049", "comment", "Crewdeck: NFS"], None) {
                Ok(_) => eprintln!("Cortafuegos: abierto el puerto de NFS (hay carpetas por NFS)"),
                Err(e) => eprintln!("Cortafuegos: no se pudo abrir el puerto de NFS: {e}"),
            }
        }
    }
}

/// Syncthing (encargo 57b): 22000 por TCP y UDP, y 21027/udp para encontrarse en la red de casa.
const SYNCTHING: [(&str, &str); 3] = [("22000", "tcp"), ("22000", "udp"), ("21027", "udp")];
const NOTA_SYNCTHING: &str = "Crewdeck: Syncthing";
/// DLNA (encargo 69): la página y los archivos (8200/tcp) y el anuncio SSDP (1900/udp), solo desde la red de casa.
const DLNA: [(&str, &str); 2] = [("8200", "tcp"), ("1900", "udp")];
const NOTA_DLNA: &str = "Crewdeck: DLNA";
/// La deja root al abrir los puertos del DLNA (y la quita al cerrarlos): al activar el cortafuegos se vuelven a poner.
const MARCA_DLNA: &str = "/etc/crewdeck/dlna";

/// Una red de casa para una regla de root: IPv4 privada (10/8, 172.16/12, 192.168/16) escrita como red base/prefijo
/// canónica («192.168.0.0/24», no «192.168.0.7/24» ni «192.168.000.0/24»). Nada de texto libre ni de redes públicas:
/// estas cadenas acaban como argumentos de ufw.
pub(crate) fn red_local_valida(r: &str) -> bool {
    let Some((ip, p)) = crate::red::cidr(r) else { return false };
    let Ok(dir) = ip.parse::<std::net::Ipv4Addr>() else { return false };
    if dir.to_string() != ip {
        return false;
    }
    let n = u32::from(dir);
    let mascara = if p == 32 { u32::MAX } else { !(u32::MAX >> p) };
    let privada = (n >> 24 == 10 && p >= 8) || (n >> 20 == 0xAC1 && p >= 12) || (n >> 16 == 0xC0A8 && p >= 16);
    privada && n & mascara == n
}

/// Qué quitar (el texto de cada regla, para `ufw delete`) y qué poner (red, puerto, proto) para que Syncthing entre solo
/// desde `redes`. Solo mira las reglas con la nota de Syncthing: las de «from any» de antes se quitan.
pub(crate) fn plan_syncthing(reglas: &[Value], redes: &[String]) -> (Vec<String>, Vec<(String, &'static str, &'static str)>) {
    plan_puertos(NOTA_SYNCTHING, &SYNCTHING, reglas, redes)
}

/// Lo mismo para cualquier servicio con su nota y sus puertos (Syncthing, DLNA).
pub(crate) fn plan_puertos(nota: &str, puertos: &[(&'static str, &'static str)], reglas: &[Value], redes: &[String]) -> (Vec<String>, Vec<(String, &'static str, &'static str)>) {
    let mut redes: Vec<&String> = redes.iter().filter(|r| red_local_valida(r)).collect();
    redes.sort();
    redes.dedup();
    let nuestras: Vec<&Value> = reglas.iter().filter(|r| r["nota"] == nota).collect();
    let quiero = |r: &Value| {
        r["accion"] == "allow"
            && r["desde"].as_str().is_some_and(|d| redes.iter().any(|x| x.as_str() == d))
            && puertos.iter().any(|(p, pr)| r["puerto"] == *p && r["proto"] == *pr)
    };
    let quitar = nuestras.iter().filter(|r| !quiero(**r)).filter_map(|r| r["texto"].as_str().map(String::from)).collect();
    let mut poner = vec![];
    for red in &redes {
        for (p, pr) in puertos.iter().copied() {
            if !nuestras.iter().any(|r| quiero(*r) && r["desde"] == red.as_str() && r["puerto"] == p && r["proto"] == pr) {
                poner.push((red.to_string(), p, pr));
            }
        }
    }
    (quitar, poner)
}

/// Con Syncthing y el cortafuegos activo, sus puertos solo desde las redes locales del servidor (auditoría del 21-dic:
/// antes iban «from any»). Corre en root, que calcula las redes él mismo con `ip` (no llegan del núcleo) y las valida.
/// Primero pone las nuevas y después quita las que sobran, para no dejar un hueco. Sin redes (aún sin red al arrancar)
/// no toca nada: se arreglará en el siguiente arranque.
pub fn abrir_syncthing_si_activo() {
    if Path::new(UFW).exists() && activo_root().is_ok_and(|(a, _)| a) {
        poner_syncthing();
    }
}

/// Las reglas del DLNA al día (solo desde las redes de casa, que calcula root), esté o no activo el cortafuegos.
fn poner_dlna() {
    let (_, redes, _) = crate::vpn::redes_de_casa();
    let redes: Vec<String> = redes.into_iter().filter(|r| red_local_valida(r)).collect();
    if redes.is_empty() {
        eprintln!("Cortafuegos: no encuentro la red local de este equipo; los puertos del DLNA se quedan como están");
        return;
    }
    let Ok(reglas) = reglas_root() else { return };
    let (quitar, poner) = plan_puertos(NOTA_DLNA, &DLNA, &reglas, &redes);
    for (red, puerto, proto) in &poner {
        if let Err(e) = crate::ayudante::orden(UFW, &["allow", "proto", proto, "from", red, "to", "any", "port", puerto, "comment", NOTA_DLNA], None) {
            return eprintln!("Cortafuegos: no se pudo abrir {puerto}/{proto} desde {red} para el DLNA: {e}");
        }
    }
    for texto in &quitar {
        let mut args = vec!["delete"];
        args.extend(texto.split_whitespace());
        let _ = crate::ayudante::orden(UFW, &args, None);
    }
}

/// Fuera todas las reglas del DLNA.
fn quitar_dlna() -> Result<(), String> {
    for r in reglas_root()?.iter().filter(|r| r["nota"] == NOTA_DLNA) {
        if let Some(texto) = r["texto"].as_str() {
            let mut args = vec!["delete"];
            args.extend(texto.split_whitespace());
            crate::ayudante::orden(UFW, &args, None)?;
        }
    }
    Ok(())
}

/// Las reglas de Syncthing al día (ver `abrir_syncthing_si_activo`), esté o no activo el cortafuegos.
fn poner_syncthing() {
    let (_, redes, _) = crate::vpn::redes_de_casa();
    let redes: Vec<String> = redes.into_iter().filter(|r| red_local_valida(r)).collect();
    if redes.is_empty() {
        eprintln!("Cortafuegos: no encuentro la red local de este equipo; los puertos de Syncthing se quedan como están");
        return;
    }
    let reglas = match reglas_root() {
        Ok(r) => r,
        Err(e) => return eprintln!("Cortafuegos: no se pudieron leer las reglas para Syncthing: {e}"),
    };
    let (quitar, poner) = plan_syncthing(&reglas, &redes);
    let mut bien = true;
    for (red, puerto, proto) in &poner {
        if let Err(e) = crate::ayudante::orden(UFW, &["allow", "proto", proto, "from", red, "to", "any", "port", puerto, "comment", NOTA_SYNCTHING], None) {
            eprintln!("Cortafuegos: no se pudo abrir {puerto}/{proto} desde {red} para Syncthing: {e}");
            bien = false;
        }
    }
    if !bien {
        return;
    }
    for texto in &quitar {
        let mut args = vec!["delete"];
        args.extend(texto.split_whitespace());
        if let Err(e) = crate::ayudante::orden(UFW, &args, None) {
            eprintln!("Cortafuegos: no se pudo quitar «{texto}» de Syncthing: {e}");
        }
    }
    if !poner.is_empty() || !quitar.is_empty() {
        eprintln!("Cortafuegos: Syncthing solo desde {}", redes.join(", "));
    }
}

fn apagar() -> Result<(), String> {
    crate::ayudante::orden(UFW, &["disable"], None).map(|_| ())?;
    let _ = std::fs::remove_file(MARCA);
    Ok(())
}

pub fn apagar_si_quedo_pendiente() -> Option<String> {
    Path::new(MARCA).exists().then(|| match apagar() {
        Ok(()) => "se apagó el cortafuegos: se había activado y nadie lo confirmó".to_string(),
        Err(e) => format!("no se pudo apagar el cortafuegos sin confirmar: {e}"),
    })
}

pub fn atender_root(accion: &str, a: &Value) -> Result<Value, String> {
    if !Path::new(UFW).exists() {
        return Err("Este equipo no tiene ufw (el cortafuegos de Ubuntu): instálalo con «sudo apt install ufw»".into());
    }
    let puerto_crewdeck = a["puerto_crewdeck"].as_u64().filter(|p| (1..=65535).contains(p)).unwrap_or(8080) as u16;
    match accion {
        // DLNA (encargo 69): abrir o cerrar sus puertos, solo desde la red de casa. Nada llega del núcleo salvo «abrir».
        "cf_dlna" => {
            if a["abrir"] == true {
                std::fs::create_dir_all("/etc/crewdeck").map_err(|e| e.to_string())?;
                std::fs::write(MARCA_DLNA, "").map_err(|e| e.to_string())?;
                poner_dlna();
            } else {
                let _ = std::fs::remove_file(MARCA_DLNA);
                quitar_dlna()?;
            }
            Ok(json!({ "ok": true }))
        }
        // Rango de puertos de «Mis apps» (una app por puerto, auditoría 2026-12): con el cortafuegos activo, abrirlo
        // si falta. Lo pide el núcleo al arrancar; el rango sale de su puerto, no de lo que mande.
        "cf_apps" => {
            let pa = a["puerto_apps"].as_u64().filter(|p| (1..=65535).contains(p)).ok_or("Falta el puerto de Mis apps")? as u16;
            if !activo_root()?.0 {
                return Ok(json!({ "ok": true, "abierto": null }));
            }
            let r = abrir_apps(&reglas_root()?, pa)?;
            Ok(json!({ "ok": true, "abierto": r }))
        }
        "cf_estado" => {
            let (activo, por_defecto) = activo_root()?;
            let reglas = reglas_root()?;
            let quedan = PENDIENTE.lock().unwrap_or_else(|x| x.into_inner()).is_some();
            Ok(json!({ "activo": activo, "por_defecto": por_defecto, "reglas": reglas, "pendiente": quedan }))
        }
        "cf_regla" => {
            let args = argumentos(a)?;
            let p = a["puerto"].as_str().unwrap_or("");
            if args[0] == "deny" && p.parse::<u16>().ok() == Some(puerto_crewdeck) {
                return Err(format!("No se puede bloquear el puerto de Crewdeck ({puerto_crewdeck}): te quedarías fuera"));
            }
            let r: Vec<&str> = args.iter().map(String::as_str).collect();
            crate::ayudante::orden(UFW, &r, None)?;
            Ok(json!({ "regla": args[..args.len() - 2].join(" ") }))
        }
        "cf_quitar" => {
            let texto = a["texto"].as_str().unwrap_or("");
            let reglas = reglas_root()?;
            let Some(i) = reglas.iter().position(|r| r["texto"] == texto) else { return Err("Esa regla ya no existe".into()) };
            let (activo, _) = activo_root()?;
            let mut sin = reglas.clone();
            sin.remove(i);
            if activo && abre_desde_todo(&reglas, puerto_crewdeck) && !abre_desde_todo(&sin, puerto_crewdeck) {
                return Err(format!("Es la regla que deja entrar a Crewdeck ({puerto_crewdeck}): si la quitas con el cortafuegos activo te quedarías fuera"));
            }
            let mut args = vec!["delete"];
            args.extend(texto.split_whitespace());
            crate::ayudante::orden(UFW, &args, None)?;
            Ok(json!({ "quitada": texto }))
        }
        "cf_activar" => {
            let mut g = PENDIENTE.lock().unwrap_or_else(|x| x.into_inner());
            if g.is_some() {
                return Err("Ya hay una activación esperando confirmación".into());
            }
            let (activo, _) = activo_root()?;
            if activo {
                return Err("El cortafuegos ya está activo".into());
            }
            // Antes de cerrar nada: que Crewdeck y SSH sigan entrando.
            let reglas = reglas_root()?;
            let mut puestas = vec![];
            if !abre_desde_todo(&reglas, puerto_crewdeck) {
                crate::ayudante::orden(UFW, &["allow", &format!("{puerto_crewdeck}/tcp"), "comment", "Crewdeck: panel"], None)?;
                puestas.push(format!("{puerto_crewdeck}/tcp (Crewdeck)"));
            }
            let puerto_apps = a["puerto_apps"].as_u64().filter(|p| (1..=65535).contains(p)).map(|p| p as u16);
            if let Some(pa) = puerto_apps.filter(|pa| !abre_desde_todo(&reglas, *pa)) {
                crate::ayudante::orden(UFW, &["allow", &format!("{pa}/tcp"), "comment", "Crewdeck: Mis apps"], None)?;
                puestas.push(format!("{pa}/tcp (Crewdeck, Mis apps)"));
            }
            if let Some(r) = puerto_apps.and_then(|pa| abrir_apps(&reglas, pa).transpose()) {
                puestas.push(format!("{} (Crewdeck, cada app de Mis apps)", r?));
            }
            let ssh = crate::red::puertos_root().ok().and_then(|v| v.as_array().cloned()).unwrap_or_default().iter().any(|p| p["puerto"] == 22 && p["proto"] == "tcp");
            if ssh && !abre_desde_todo(&reglas, 22) {
                crate::ayudante::orden(UFW, &["allow", "22/tcp", "comment", "Crewdeck: SSH"], None)?;
                puestas.push("22/tcp (SSH)".into());
            }
            if smb_en_marcha() && abrir_smb(&reglas)? {
                puestas.push("SMB (carpetas compartidas)".into());
            }
            if Path::new(crate::sincronizar::DROPIN).exists() {
                // Syncthing instalado: sus puertos, solo desde la red local.
                poner_syncthing();
            }
            if Path::new(MARCA_DLNA).exists() {
                poner_dlna();
            }
            std::fs::create_dir_all("/etc/crewdeck").map_err(|e| e.to_string())?;
            std::fs::write(MARCA, "").map_err(|e| e.to_string())?;
            if let Err(e) = crate::ayudante::orden(UFW, &["--force", "enable"], None) {
                let _ = std::fs::remove_file(MARCA);
                return Err(e);
            }
            let t = crate::red::token();
            *g = Some(Pendiente { token: t.clone() });
            drop(g);
            let esperado = t.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(SEGUNDOS));
                let mut g = PENDIENTE.lock().unwrap_or_else(|x| x.into_inner());
                if g.as_ref().is_some_and(|p| p.token == esperado) {
                    *g = None;
                    match apagar() {
                        Ok(()) => eprintln!("Cortafuegos: nadie confirmó en {SEGUNDOS} s; apagado de nuevo"),
                        Err(e) => eprintln!("Cortafuegos: no se pudo apagar tras la cuenta atrás: {e}"),
                    }
                }
            });
            Ok(json!({ "token": t, "segundos": SEGUNDOS, "reglas_puestas": puestas }))
        }
        "cf_confirmar" => {
            let t = a["token"].as_str().unwrap_or("");
            let mut g = PENDIENTE.lock().unwrap_or_else(|x| x.into_inner());
            match g.as_ref() {
                Some(p) if crate::red::iguales(&p.token, t) => {
                    *g = None;
                    let _ = std::fs::remove_file(MARCA);
                    Ok(json!({ "confirmado": true }))
                }
                _ => Err("No hay nada que confirmar (¿pasaron los 60 s?)".into()),
            }
        }
        "cf_desactivar" => {
            *PENDIENTE.lock().unwrap_or_else(|x| x.into_inner()) = None;
            apagar()?;
            Ok(json!({ "activo": false }))
        }
        _ => Err("Acción desconocida".into()),
    }
}

// ---------- API ----------

async fn pedir(e: &Estado, accion: &str, mut args: Value, codigo: StatusCode) -> R<Value> {
    args["puerto_crewdeck"] = json!(e.0.config.puerto);
    args["puerto_apps"] = json!(crate::intermediario::puerto(e));
    crate::ayudante::pedir(accion, args, Duration::from_secs(60))
        .await
        .map_err(|m| error(if m.contains("no está en marcha") { StatusCode::SERVICE_UNAVAILABLE } else if m.contains("no tiene ufw") { StatusCode::NOT_IMPLEMENTED } else { codigo }, &m))
}

/// Estado, reglas y qué pasa con cada puerto en escucha.
pub async fn estado(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let mut r = pedir(&e, "cf_estado", json!({}), StatusCode::INTERNAL_SERVER_ERROR).await?;
    let activo = r["activo"] == true;
    let reglas: Vec<Value> = r["reglas"].as_array().cloned().unwrap_or_default();
    let docker = crate::docker::puertos_publicados().await;
    let mut vistos = std::collections::BTreeSet::new();
    let mut puertos = vec![];
    for p in crate::ayudante::pedir("puertos", json!({}), Duration::from_secs(20)).await.ok().and_then(|v| v.as_array().cloned()).unwrap_or_default() {
        let (Some(n), Some(proto)) = (p["puerto"].as_u64(), p["proto"].as_str()) else { continue };
        let dir = p["direccion"].as_str().unwrap_or("");
        // Lo que solo escucha en el propio equipo no se ve desde fuera, haya cortafuegos o no.
        // 68/udp es el cliente DHCP del propio equipo (las respuestas siempre entran).
        if dir.starts_with("127.") || dir == "::1" || (n == 68 && proto == "udp") || !vistos.insert((n, proto.to_string())) {
            continue;
        }
        let n16 = n as u16;
        let llega = if docker.contains_key(&n16) {
            "docker"
        } else if !activo {
            "abierto"
        } else if reglas.iter().any(|r| r["accion"] == "allow" && r["desde"].is_null() && r["proto"].as_str().is_none_or(|x| x == proto) && r["puerto"].as_str().is_some_and(|x| incluye(x, n16))) {
            "abierto"
        } else if reglas.iter().any(|r| r["accion"] == "allow" && r["puerto"].as_str().is_some_and(|x| incluye(x, n16))) {
            "limitado"
        } else {
            "cerrado"
        };
        puertos.push(json!({ "puerto": n, "proto": proto, "proceso": p["proceso"], "desde_fuera": llega }));
    }
    let pc = e.0.config.puerto;
    for x in r["reglas"].as_array_mut().into_iter().flatten() {
        let protegida = activo && x["accion"] == "allow" && x["desde"].is_null() && x["puerto"].as_str() == Some(&pc.to_string());
        x["protegida"] = json!(protegida);
    }
    r["puertos"] = json!(puertos);
    r["aviso_docker"] = json!(AVISO_DOCKER);
    r["puerto_crewdeck"] = json!(pc);
    Ok(Json(r))
}

#[derive(serde::Deserialize)]
pub struct ConContrasena {
    mi_contrasena: String,
}

pub async fn activar(State(e): State<Estado>, axum::extract::ConnectInfo(dir): axum::extract::ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Json(p): Json<ConContrasena>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    pedir(&e, "cf_activar", json!({}), StatusCode::CONFLICT).await.map(Json)
}

#[derive(serde::Deserialize)]
pub struct Confirmar {
    token: String,
}

/// Con sesión: la dirección no cambia, así que la página confirma sola si sigue llegando.
pub async fn confirmar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Confirmar>) -> R<Json<Value>> {
    admin(&e, &h)?;
    if p.token.len() != 48 || !p.token.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(error(StatusCode::BAD_REQUEST, "Confirmación no válida"));
    }
    pedir(&e, "cf_confirmar", json!({ "token": p.token }), StatusCode::GONE).await.map(Json)
}

pub async fn desactivar(State(e): State<Estado>, axum::extract::ConnectInfo(dir): axum::extract::ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Json(p): Json<ConContrasena>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    pedir(&e, "cf_desactivar", json!({}), StatusCode::INTERNAL_SERVER_ERROR).await.map(Json)
}

pub async fn nueva_regla(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Value>) -> R<(StatusCode, Json<Value>)> {
    admin(&e, &h)?;
    argumentos(&p).map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    let a = json!({ "accion": p["accion"], "puerto": p["puerto"], "proto": p["proto"], "desde": p["desde"], "nota": p["nota"] });
    pedir(&e, "cf_regla", a, StatusCode::BAD_REQUEST).await.map(|v| (StatusCode::CREATED, Json(v)))
}

/// Quitar por su número en la lista de `GET` (empieza en 1).
pub async fn quitar_regla(State(e): State<Estado>, h: HeaderMap, Ruta(n): Ruta<usize>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let r = pedir(&e, "cf_estado", json!({}), StatusCode::INTERNAL_SERVER_ERROR).await?;
    let texto = r["reglas"].as_array().and_then(|v| n.checked_sub(1).and_then(|i| v.get(i))).and_then(|x| x["texto"].as_str()).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa regla no existe"))?.to_string();
    pedir(&e, "cf_quitar", json!({ "texto": texto }), StatusCode::CONFLICT).await.map(Json)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn leer_reglas() {
        let r = analizar_regla("ufw allow from 192.168.122.0/24 to any port 22 proto tcp comment 'Crewdeck: prueba'").unwrap();
        assert_eq!(r["desde"], "192.168.122.0/24");
        assert_eq!(r["puerto"], "22");
        assert_eq!(r["proto"], "tcp");
        assert_eq!(r["nota"], "Crewdeck: prueba");
        assert_eq!(r["texto"], "allow from 192.168.122.0/24 to any port 22 proto tcp");
        let s = analizar_regla("ufw allow 8080/tcp").unwrap();
        assert!(s["desde"].is_null() && s["puerto"] == "8080" && s["proto"] == "tcp");
        assert!(analizar_regla("Added user rules (see 'ufw status' for running firewall):").is_none());
        let todas = vec![s, analizar_regla("ufw allow 6000:6010/tcp").unwrap()];
        assert!(abre_desde_todo(&todas, 8080) && abre_desde_todo(&todas, 6005) && !abre_desde_todo(&todas, 22));
        assert!(!abre_desde_todo(&[r], 22));
        let m = analizar_regla("ufw allow proto tcp from any to any port 139,445 comment 'Crewdeck: SMB'").unwrap();
        assert!(m["desde"].is_null() && m["proto"] == "tcp" && m["puerto"] == "139,445" && m["nota"] == "Crewdeck: SMB");
        assert!(abre_desde_todo(&[m], 445) && incluye("139,445", 139) && !incluye("139,445", 140));
    }

    #[test]
    fn reglas_nuevas() {
        let a = argumentos(&json!({ "accion": "allow", "puerto": "8096", "proto": "tcp" })).unwrap();
        assert_eq!(a.join(" "), "allow 8096/tcp comment Crewdeck");
        let b = argumentos(&json!({ "accion": "deny", "puerto": "22", "proto": "ambos", "desde": "192.168.0.0/24", "nota": "solo casa" })).unwrap();
        assert_eq!(b.join(" "), "deny from 192.168.0.0/24 to any port 22 comment Crewdeck: solo casa");
        assert!(argumentos(&json!({ "accion": "allow", "puerto": "0" })).is_err());
        assert!(argumentos(&json!({ "accion": "allow", "puerto": "10:5" })).is_err());
        assert!(argumentos(&json!({ "accion": "allow", "puerto": "10:20", "proto": "ambos" })).is_err());
        assert!(argumentos(&json!({ "accion": "allow", "puerto": "80", "desde": "x; rm" })).is_err());
        assert!(argumentos(&json!({ "accion": "allow", "puerto": "80", "nota": "a'b" })).is_err());
        assert!(argumentos(&json!({ "accion": "reject", "puerto": "80" })).is_err());
    }
    #[test]
    fn syncthing_solo_desde_casa() {
        for buena in ["192.168.0.0/24", "10.0.0.0/8", "172.16.0.0/12", "172.31.5.0/24", "192.168.1.7/32"] {
            assert!(red_local_valida(buena), "{buena}");
        }
        for mala in ["", "any", "0.0.0.0/0", "8.8.8.0/24", "192.168.0.7/24", "192.168.000.0/24", "10.0.0.0/7", "172.32.0.0/16",
                     "172.0.0.0/8", "192.0.0.0/8", "100.64.0.0/10", "192.168.0.0/24 to any", "192.168.0.0/24;reboot", "fe80::/10"] {
            assert!(!red_local_valida(mala), "{mala}");
        }
        let viejas: Vec<Value> = ["ufw allow proto tcp from any to any port 22000 comment 'Crewdeck: Syncthing'",
            "ufw allow proto udp from any to any port 22000 comment 'Crewdeck: Syncthing'",
            "ufw allow proto udp from any to any port 21027 comment 'Crewdeck: Syncthing'",
            "ufw allow 22/tcp comment 'Crewdeck: SSH'"].iter().filter_map(|l| analizar_regla(l)).collect();
        let redes = vec!["192.168.0.0/24".to_string(), "8.8.8.0/24".to_string(), "192.168.0.0/24".to_string()];
        let (quitar, poner) = plan_syncthing(&viejas, &redes);
        assert_eq!(quitar, vec!["allow proto tcp from any to any port 22000", "allow proto udp from any to any port 22000", "allow proto udp from any to any port 21027"]);
        assert_eq!(poner, vec![("192.168.0.0/24".to_string(), "22000", "tcp"), ("192.168.0.0/24".to_string(), "22000", "udp"), ("192.168.0.0/24".to_string(), "21027", "udp")]);
        // Ya restringidas (en el orden en que las escribe ufw): nada que hacer; si la red cambia, se cambian.
        let nuevas: Vec<Value> = ["ufw allow from 192.168.0.0/24 to any port 22000 proto tcp comment 'Crewdeck: Syncthing'",
            "ufw allow from 192.168.0.0/24 to any port 22000 proto udp comment 'Crewdeck: Syncthing'",
            "ufw allow from 192.168.0.0/24 to any port 21027 proto udp comment 'Crewdeck: Syncthing'"].iter().filter_map(|l| analizar_regla(l)).collect();
        assert_eq!(plan_syncthing(&nuevas, &redes), (vec![], vec![]));
        let (q, p) = plan_syncthing(&nuevas, &["10.1.0.0/16".to_string()]);
        assert!(q.len() == 3 && p.len() == 3 && p.iter().all(|x| x.0 == "10.1.0.0/16"));
    }
}
