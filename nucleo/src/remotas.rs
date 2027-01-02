//! Carpetas de red de otros equipos (SMB/CIFS y NFS), ene-2027. Se montan en `/mnt/crewdeck/<nombre>` y se ven en
//! Archivos («Otros discos»), en las carpetas de los agentes y donde se usen los discos montados.
//!
//! - La contraseña de SMB va cifrada en la base de datos con la llave de la bóveda (`columnas::sellar`) y solo viaja
//!   al ayudante al montar, que la escribe en un archivo 600 de usar y tirar (`credentials=`): nunca en la línea de
//!   órdenes ni en `/proc/mounts`.
//! - Fallar rápido: antes de montar se prueba el puerto (445 o 2049) con 3 s de espera, y se monta en modo `soft` con
//!   tiempos cortos para que un equipo apagado no deje colgado Archivos.
//! - Al arrancar y cada 5 minutos se montan las que tienen «al arrancar» y no están montadas (si el equipo responde).

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

const AJUSTE: &str = "carpetas_red";
const ESPERA: Duration = Duration::from_secs(40);
const MAX: usize = 30;
const DIR_CLAVES: &str = "/run/crewdeck-ayudante";

// ---------- Validación (la usan el núcleo y el ayudante) ----------

pub(crate) fn servidor_valido(s: &str) -> bool {
    !s.is_empty() && s.len() <= 253 && !s.starts_with('-') && !s.starts_with('.') && s.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c))
}

/// SMB: «recurso» o «recurso/sub/carpeta». NFS: «/ruta/exportada». Sin «..», comas, comillas ni controles.
pub(crate) fn recurso_valido(tipo: &str, r: &str) -> bool {
    let bien = !r.is_empty() && r.len() <= 200 && !r.contains("..") && !r.chars().any(|c| c.is_control() || ",\"'\\:;*?<>|".contains(c));
    match tipo {
        "smb" => bien && !r.starts_with('/') && !r.starts_with('-') && !r.ends_with('/'),
        "nfs" => bien && r.starts_with('/'),
        _ => false,
    }
}

fn usuario_valido(u: &str) -> bool {
    u.len() <= 64 && !u.chars().any(|c| c.is_control() || ",=\"".contains(c))
}

fn clave_valida(c: &str) -> bool {
    c.len() <= 256 && !c.chars().any(|x| x == '\n' || x == '\r' || x == '\0')
}

fn puerto(tipo: &str) -> u16 {
    if tipo == "nfs" { 2049 } else { 445 }
}

/// ¿El equipo responde en su puerto? 3 s como mucho (por cada dirección que resuelva el nombre).
pub(crate) fn responde(servidor: &str, tipo: &str) -> bool {
    direccion_que_responde(servidor, tipo).is_some()
}

/// La primera dirección del equipo que responde en su puerto. Lo hace el **núcleo**: el ayudante corre sin red
/// (`IPAddressDeny=any`, sin AF_INET) y no puede ni resolver nombres ni probar puertos (2027-01-01: en Nexus toda
/// carpeta de red daba «no responde»). El montaje lo hace el kernel, al que esa regla no afecta.
pub(crate) fn direccion_que_responde(servidor: &str, tipo: &str) -> Option<std::net::IpAddr> {
    let dirs = (servidor, puerto(tipo)).to_socket_addrs().ok()?;
    dirs.take(3).find(|d| TcpStream::connect_timeout(d, Duration::from_secs(3)).is_ok()).map(|d| d.ip())
}

pub(crate) fn punto(nombre: &str) -> String {
    format!("{}/{nombre}", crate::ayudante::BASE_MONTAJES)
}

fn montado(punto: &str) -> bool {
    std::fs::read_to_string("/proc/mounts").unwrap_or_default().lines().any(|l| l.split_whitespace().nth(1) == Some(punto))
}

/// `mount` en una unidad aparte con red **solo hacia ese equipo**. El ayudante corre con `IPAddressDeny=any` y el
/// kernel abre la conexión SMB/NFS con la restricción del proceso que monta (2027-01-01: «mount error(115): could
/// not connect»). Sin espacio de montajes propio: lo montado se ve en todo el equipo, como antes.
fn montar_con_red(nombre: &str, ip: std::net::IpAddr, args: &[&str]) -> Result<String, String> {
    let unidad = format!("crewdeck-red-{nombre}-{}", std::process::id());
    let permitir = format!("IPAddressAllow={ip}");
    let mut v: Vec<&str> = vec!["--wait", "--pipe", "--collect", "--quiet", "--unit", &unidad, "--description=Crewdeck: montar carpeta de red"];
    v.extend(["-p", "IPAddressDeny=any", "-p", &permitir, "-p", "NoNewPrivileges=yes", "-p", "RuntimeMaxSec=60", "/usr/bin/mount"]);
    v.extend_from_slice(args);
    crate::ayudante::orden("systemd-run", &v, None)
}

/// Opciones de mount (sin la contraseña: va en el archivo de credenciales).
pub(crate) fn opciones(tipo: &str, solo_lectura: bool, uid: u32, gid: u32, credenciales: Option<&str>, invitado: bool) -> String {
    let mut o = vec!["nosuid".to_string(), "nodev".into(), if solo_lectura { "ro".into() } else { "rw".into() }, "_netdev".into()];
    if tipo == "nfs" {
        o.extend(["soft".into(), "timeo=50".into(), "retrans=2".into()]);
    } else {
        o.extend(["soft".into(), "echo_interval=10".into(), format!("uid={uid}"), format!("gid={gid}"), "file_mode=0664".into(), "dir_mode=0775".into(), "noperm".into()]);
        if invitado {
            o.push("guest".into());
        } else if let Some(c) = credenciales {
            o.push(format!("credentials={c}"));
        }
    }
    o.join(",")
}

// ---------- Lado root (lo llama el ayudante) ----------

fn hay_cliente(tipo: &str) -> bool {
    let prog = if tipo == "nfs" { "mount.nfs" } else { "mount.cifs" };
    ["/sbin", "/usr/sbin"].iter().any(|d| std::path::Path::new(&format!("{d}/{prog}")).exists())
}

pub fn atender_root(accion: &str, a: &Value, uid: u32, gid: u32) -> Result<Value, String> {
    match accion {
        "remota_estado" => Ok(json!({ "smb": hay_cliente("smb"), "nfs": hay_cliente("nfs") })),
        "remota_montar" => {
            let tipo = a["tipo"].as_str().unwrap_or("");
            let servidor = a["servidor"].as_str().unwrap_or("");
            let recurso = a["recurso"].as_str().unwrap_or("");
            let nombre = a["nombre"].as_str().unwrap_or("");
            let usuario = a["usuario"].as_str().unwrap_or("");
            let clave = a["clave"].as_str().unwrap_or("");
            let dominio = a["dominio"].as_str().unwrap_or("");
            let solo_lectura = a["solo_lectura"].as_bool().unwrap_or(true);
            if !servidor_valido(servidor) || !recurso_valido(tipo, recurso) || !crate::ayudante::nombre_montaje_valido(nombre) {
                return Err("Datos de la carpeta de red no válidos".into());
            }
            if !usuario_valido(usuario) || !usuario_valido(dominio) || !clave_valida(clave) {
                return Err("Usuario, dominio o contraseña con caracteres no admitidos".into());
            }
            if !hay_cliente(tipo) {
                return Err(format!("Falta el cliente de {}: instálalo desde Carpetas y SMB → Carpetas de otros equipos", if tipo == "nfs" { "NFS" } else { "SMB" }));
            }
            let p = punto(nombre);
            if montado(&p) {
                return Err("Ya está montada".into());
            }
            if std::path::Path::new(&p).exists() && std::fs::read_dir(&p).map(|mut x| x.next().is_some()).unwrap_or(true) {
                return Err(format!("Ya existe {p} y no está vacío: elige otro nombre"));
            }
            // La IP ya probada por el núcleo: aquí no hay red para resolver ni probar.
            let ip = a["direccion"].as_str().and_then(|d| d.parse::<std::net::IpAddr>().ok()).ok_or("Falta la dirección del equipo")?;
            let host = match ip {
                std::net::IpAddr::V6(v6) if tipo == "nfs" => format!("[{v6}]"),
                d => d.to_string(),
            };
            std::fs::create_dir_all(&p).map_err(|e| e.to_string())?;
            let origen = if tipo == "nfs" { format!("{host}:{recurso}") } else { format!("//{host}/{recurso}") };
            let invitado = tipo == "smb" && usuario.is_empty();
            let mut archivo = None;
            if tipo == "smb" && !invitado {
                use std::io::Write;
                use std::os::unix::fs::OpenOptionsExt;
                let _ = std::fs::create_dir_all(DIR_CLAVES);
                let f = format!("{DIR_CLAVES}/cifs-{nombre}-{}", std::process::id());
                let mut h = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&f).map_err(|e| e.to_string())?;
                let mut t = format!("username={usuario}\npassword={clave}\n");
                if !dominio.is_empty() {
                    t.push_str(&format!("domain={dominio}\n"));
                }
                h.write_all(t.as_bytes()).map_err(|e| e.to_string())?;
                archivo = Some(f);
            }
            let tipo_fs = if tipo == "nfs" { "nfs" } else { "cifs" };
            let o = opciones(tipo, solo_lectura, uid, gid, archivo.as_deref(), invitado);
            let r = montar_con_red(nombre, ip, &["-t", tipo_fs, "-o", &o, &origen, &p]);
            if let Some(f) = &archivo {
                let _ = std::fs::remove_file(f);
            }
            if let Err(m) = r {
                let _ = std::fs::remove_dir(&p);
                return Err(explicar(&m));
            }
            Ok(json!({ "punto": p }))
        }
        "remota_desmontar" => {
            let nombre = a["nombre"].as_str().unwrap_or("");
            if !crate::ayudante::nombre_montaje_valido(nombre) {
                return Err("Nombre no válido".into());
            }
            let p = punto(nombre);
            // Solo lo que es de verdad una carpeta de red: los discos se desmontan desde Discos.
            let es_red = std::fs::read_to_string("/proc/mounts").unwrap_or_default().lines().any(|l| {
                let c: Vec<&str> = l.split_whitespace().collect();
                c.get(1) == Some(&p.as_str()) && c.get(2).is_some_and(|t| matches!(*t, "cifs" | "smb3" | "nfs" | "nfs4"))
            });
            if es_red {
                // Con el equipo apagado, un umount normal puede esperar mucho: en diferido.
                if crate::ayudante::orden("umount", &[&p], None).is_err() {
                    crate::ayudante::orden("umount", &["-l", &p], None).map_err(|m| if m.contains("busy") { "Está en uso: cierra lo que la use y vuelve a intentarlo".to_string() } else { m })?;
                }
            } else if montado(&p) {
                return Err("Eso no es una carpeta de red".into());
            }
            let _ = std::fs::remove_dir(&p);
            Ok(json!({ "punto": p }))
        }
        _ => Err("Acción desconocida".into()),
    }
}

/// Los errores de mount en lenguaje normal.
fn explicar(m: &str) -> String {
    let l = m.to_lowercase();
    if l.contains("permission denied") || l.contains("error(13)") {
        "El otro equipo no dejó entrar: revisa el usuario y la contraseña".into()
    } else if l.contains("no such file") || l.contains("error(2)") {
        "Esa carpeta no existe en el otro equipo (revisa el nombre del recurso)".into()
    } else if l.contains("access denied by server") {
        "El servidor NFS no comparte esa carpeta con este equipo (revisa sus exports)".into()
    } else if l.contains("host is down") || l.contains("timed out") || l.contains("error(112)") {
        "El otro equipo no responde".into()
    } else {
        format!("No se pudo montar: {}", m.trim())
    }
}

// ---------- Lo guardado ----------

fn leer(e: &Estado) -> Vec<Value> {
    e.0.datos.ajuste(AJUSTE).and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok()).unwrap_or_default()
}

fn guardar(e: &Estado, l: &[Value]) -> R<()> {
    e.0.datos.poner_ajuste(AJUSTE, &Value::Array(l.to_vec()).to_string()).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))
}

/// Sin la contraseña, con si está montada ahora.
fn vista(c: &Value) -> Value {
    let nombre = c["nombre"].as_str().unwrap_or("");
    let p = punto(nombre);
    json!({
        "nombre": nombre, "tipo": c["tipo"], "servidor": c["servidor"], "recurso": c["recurso"], "usuario": c["usuario"],
        "dominio": c["dominio"], "solo_lectura": c["solo_lectura"], "al_arrancar": c["al_arrancar"],
        "con_clave": c["clave"].as_str().is_some_and(|x| !x.is_empty()), "punto": p, "montada": montado(&p),
        "error": c["error"], "creado": c["creado"],
    })
}

async fn montar_guardada(c: &Value) -> Result<(), String> {
    let clave = match c["clave"].as_str().filter(|x| !x.is_empty()) {
        Some(s) => crate::columnas::abrir(s).ok_or("Los secretos están bloqueados: desbloquéalos para montar esta carpeta")?,
        None => String::new(),
    };
    let (srv, tipo) = (c["servidor"].as_str().unwrap_or("").to_string(), c["tipo"].as_str().unwrap_or("").to_string());
    let (s2, t2) = (srv.clone(), tipo.clone());
    let ip = tokio::task::spawn_blocking(move || direccion_que_responde(&s2, &t2)).await.ok().flatten()
        .ok_or_else(|| format!("{srv} no responde (puerto {}): ¿está encendido y en la red?", puerto(&tipo)))?;
    crate::ayudante::pedir(
        "remota_montar",
        json!({ "tipo": c["tipo"], "servidor": c["servidor"], "direccion": ip.to_string(), "recurso": c["recurso"], "nombre": c["nombre"], "usuario": c["usuario"], "dominio": c["dominio"], "clave": clave, "solo_lectura": c["solo_lectura"] }),
        ESPERA,
    )
    .await
    .map(|_| ())
}

fn anotar_error(e: &Estado, nombre: &str, m: Option<&str>) {
    let mut l = leer(e);
    if let Some(c) = l.iter_mut().find(|c| c["nombre"] == nombre) {
        c["error"] = m.map(|x| json!(x)).unwrap_or(Value::Null);
        let _ = guardar(e, &l);
    }
}

/// Al arrancar y cada 5 minutos: monta las de «al arrancar» que no estén montadas y cuyo equipo responda.
pub fn al_arrancar(e: Estado) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(20)).await;
        loop {
            if crate::ayudante::disponible() {
                for c in leer(&e) {
                    let nombre = c["nombre"].as_str().unwrap_or("").to_string();
                    if c["al_arrancar"].as_bool() != Some(true) || montado(&punto(&nombre)) {
                        continue;
                    }
                    let (srv, tipo) = (c["servidor"].as_str().unwrap_or("").to_string(), c["tipo"].as_str().unwrap_or("").to_string());
                    if !tokio::task::spawn_blocking(move || responde(&srv, &tipo)).await.unwrap_or(false) {
                        continue;
                    }
                    match montar_guardada(&c).await {
                        Ok(()) => {
                            anotar_error(&e, &nombre, None);
                            crate::bitacora::anotar(&e, "sistema", &format!("Carpeta de red «{nombre}» montada otra vez"), Value::Null);
                        }
                        Err(m) => anotar_error(&e, &nombre, Some(&m)),
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(300)).await;
        }
    });
}

// ---------- API (administradores) ----------

fn ayudante_err(m: String) -> crate::api::Error {
    let st = if m.contains("no está en marcha") || m.contains("tardó") { StatusCode::SERVICE_UNAVAILABLE } else { StatusCode::BAD_REQUEST };
    error(st, &m)
}

pub async fn lista(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let disponible = crate::ayudante::disponible();
    let st = if disponible { crate::ayudante::pedir("remota_estado", json!({}), ESPERA).await.ok() } else { None };
    Ok(Json(json!({
        "ayudante": disponible,
        "cliente_smb": st.as_ref().map(|s| s["smb"].clone()).unwrap_or(json!(false)),
        "cliente_nfs": st.as_ref().map(|s| s["nfs"].clone()).unwrap_or(json!(false)),
        "carpetas": leer(&e).iter().map(vista).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct Nueva {
    nombre: String,
    tipo: String,
    servidor: String,
    recurso: String,
    #[serde(default)]
    usuario: String,
    #[serde(default)]
    clave: String,
    #[serde(default)]
    dominio: String,
    #[serde(default = "si")]
    solo_lectura: bool,
    #[serde(default = "si")]
    al_arrancar: bool,
    #[serde(default)]
    mi_contrasena: String,
}
fn si() -> bool {
    true
}

pub async fn crear(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Nueva>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let servidor = p.servidor.trim().trim_start_matches("\\\\").trim_start_matches("//").trim_end_matches('/').to_string();
    let recurso = p.recurso.trim().trim_start_matches(if p.tipo == "smb" { '/' } else { '\0' }).trim_end_matches('/').to_string();
    let recurso = if p.tipo == "nfs" && recurso.is_empty() { "/".to_string() } else { recurso };
    let bad = |m: &str| error(StatusCode::BAD_REQUEST, m);
    if !matches!(p.tipo.as_str(), "smb" | "nfs") {
        return Err(bad("Tipo no válido: SMB o NFS"));
    }
    if !crate::ayudante::nombre_montaje_valido(&p.nombre) {
        return Err(bad("Nombre no válido: letras, números, - y _ (hasta 40)"));
    }
    if !servidor_valido(&servidor) {
        return Err(bad("Equipo no válido: escribe su IP o su nombre en la red (p. ej. 192.168.0.20 o nas.local)"));
    }
    if !recurso_valido(&p.tipo, &recurso) {
        return Err(bad(if p.tipo == "nfs" { "Ruta no válida: la carpeta exportada, empezando por / (p. ej. /srv/fotos)" } else { "Recurso no válido: el nombre de la carpeta compartida (p. ej. Fotos o Fotos/2026)" }));
    }
    if !usuario_valido(&p.usuario) || !usuario_valido(&p.dominio) || !clave_valida(&p.clave) {
        return Err(bad("Usuario, dominio o contraseña con caracteres no admitidos"));
    }
    let mut l = leer(&e);
    if l.len() >= MAX {
        return Err(bad(&format!("Como mucho {MAX} carpetas de red")));
    }
    if l.iter().any(|c| c["nombre"] == p.nombre.as_str()) || std::path::Path::new(&punto(&p.nombre)).exists() {
        return Err(error(StatusCode::CONFLICT, "Ya hay algo con ese nombre en /mnt/crewdeck: elige otro"));
    }
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let clave = if p.tipo == "smb" && !p.clave.is_empty() { crate::columnas::sellar(&p.clave).map_err(|m| error(StatusCode::CONFLICT, &m))? } else { String::new() };
    let c = json!({
        "nombre": p.nombre, "tipo": p.tipo, "servidor": servidor, "recurso": recurso,
        "usuario": if p.tipo == "smb" { p.usuario.trim() } else { "" }, "dominio": if p.tipo == "smb" { p.dominio.trim() } else { "" },
        "clave": clave, "solo_lectura": p.solo_lectura, "al_arrancar": p.al_arrancar, "creado": crate::datos::ahora(),
    });
    // Primero se monta: si no entra, no se guarda nada (así se corrige el usuario o la ruta sin borrar).
    montar_guardada(&c).await.map_err(ayudante_err)?;
    l.push(c.clone());
    guardar(&e, &l)?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} conectó la carpeta de red «{}» ({} {}:{})", yo.usuario, p.nombre, p.tipo.to_uppercase(), servidor, recurso), Value::Null);
    Ok((StatusCode::CREATED, Json(vista(&c))))
}

pub async fn montar(State(e): State<Estado>, h: HeaderMap, Path(nombre): Path<String>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let c = leer(&e).into_iter().find(|c| c["nombre"] == nombre.as_str()).ok_or_else(|| error(StatusCode::NOT_FOUND, "No hay una carpeta de red con ese nombre"))?;
    if let Err(m) = montar_guardada(&c).await {
        anotar_error(&e, &nombre, Some(&m));
        return Err(ayudante_err(m));
    }
    anotar_error(&e, &nombre, None);
    Ok(Json(vista(&c)))
}

pub async fn desmontar(State(e): State<Estado>, h: HeaderMap, Path(nombre): Path<String>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let c = leer(&e).into_iter().find(|c| c["nombre"] == nombre.as_str()).ok_or_else(|| error(StatusCode::NOT_FOUND, "No hay una carpeta de red con ese nombre"))?;
    crate::ayudante::pedir("remota_desmontar", json!({ "nombre": nombre }), ESPERA).await.map_err(ayudante_err)?;
    Ok(Json(vista(&c)))
}

pub async fn quitar(State(e): State<Estado>, h: HeaderMap, Path(nombre): Path<String>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let mut l = leer(&e);
    let antes = l.len();
    l.retain(|c| c["nombre"] != nombre.as_str());
    if l.len() == antes {
        return Err(error(StatusCode::NOT_FOUND, "No hay una carpeta de red con ese nombre"));
    }
    if crate::ayudante::disponible() {
        crate::ayudante::pedir("remota_desmontar", json!({ "nombre": nombre }), ESPERA).await.map_err(ayudante_err)?;
    }
    guardar(&e, &l)?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} quitó la carpeta de red «{nombre}»", yo.usuario), Value::Null);
    Ok(Json(json!({ "nombre": nombre, "quitada": true })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn validaciones() {
        for s in ["192.168.0.20", "nas.local", "mi-nas", "fe80--1.ipv6-literal.net"] {
            assert!(servidor_valido(s), "{s}");
        }
        for s in ["", "-o", ".x", "a b", "a/b", "a;b", "a,b"] {
            assert!(!servidor_valido(s), "{s}");
        }
        assert!(recurso_valido("smb", "Fotos") && recurso_valido("smb", "Fotos de casa/2026"));
        for r in ["", "/Fotos", "-x", "a/../b", "a,b", "a\"b", "Fotos/", "a\nb"] {
            assert!(!recurso_valido("smb", r), "{r}");
        }
        assert!(recurso_valido("nfs", "/srv/fotos") && !recurso_valido("nfs", "srv") && !recurso_valido("nfs", "/a/../etc") && !recurso_valido("otro", "/x"));
        assert!(usuario_valido("ana") && usuario_valido("") && !usuario_valido("a,b") && !usuario_valido("a=b"));
        assert!(clave_valida("con espacios, comas y = vale") && !clave_valida("dos\nlíneas"));
    }

    #[test]
    fn opciones_de_mount() {
        let o = opciones("smb", false, 998, 997, Some("/run/crewdeck-ayudante/cifs-x-1"), false);
        assert!(o.contains("rw") && o.contains("soft") && o.contains("uid=998") && o.contains("gid=997") && o.contains("credentials=/run/") && o.contains("nosuid") && o.contains("nodev"));
        assert!(!o.contains("password"));
        assert!(opciones("smb", true, 1, 1, None, true).contains("guest"));
        let n = opciones("nfs", true, 1, 1, None, false);
        assert!(n.contains("ro") && n.contains("soft") && n.contains("timeo=50") && !n.contains("uid="));
    }

    #[test]
    fn root_rechaza_lo_malo() {
        for malo in [
            json!({ "tipo": "smb", "servidor": "-oexec", "recurso": "x", "nombre": "n" }),
            json!({ "tipo": "smb", "servidor": "nas", "recurso": "../etc", "nombre": "n" }),
            json!({ "tipo": "nfs", "servidor": "nas", "recurso": "/x", "nombre": "../../etc" }),
            json!({ "tipo": "smb", "servidor": "nas", "recurso": "x", "nombre": "n", "clave": "a\nusername=root" }),
            json!({ "tipo": "ftp", "servidor": "nas", "recurso": "/x", "nombre": "n" }),
        ] {
            assert!(atender_root("remota_montar", &malo, 1, 1).is_err(), "{malo}");
        }
        assert!(atender_root("remota_desmontar", &json!({ "nombre": "../x" }), 1, 1).is_err());
        assert!(atender_root("remota_otra", &json!({}), 1, 1).is_err());
        assert!(explicar("mount error(13): Permission denied").contains("usuario y la contraseña"));
    }
}
