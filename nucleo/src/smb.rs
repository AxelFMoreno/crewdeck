//! Compartir carpetas por SMB (DISENO §5.22).
//! El núcleo guarda qué se comparte; el ayudante (root) escribe la configuración de Samba, crea los usuarios SMB
//! (cuentas sin acceso al sistema, del grupo `crewdeck-smb`) y vuelve a comprobarlo todo por su cuenta.
//! Las contraseñas SMB no se guardan en Crewdeck: solo las tiene Samba (como hash NT en su base).

use crate::api::{admin, error, Estado, R};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path as Ruta;
use std::time::Duration;

pub const GRUPO: &str = "crewdeck-smb";
const CONF: &str = "/etc/samba/crewdeck.conf";
const SMB_CONF: &str = "/etc/samba/smb.conf";
const PAPELERA: &str = ".papelera-crewdeck";
const RESERVADOS: [&str; 6] = ["global", "homes", "printers", "print$", "ipc$", "netlogon"];

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS smb_compartidas (
           id INTEGER PRIMARY KEY, nombre TEXT NOT NULL UNIQUE COLLATE NOCASE, fuente TEXT NOT NULL, ruta TEXT NOT NULL,
           solo_lectura INTEGER NOT NULL DEFAULT 0, visible INTEGER NOT NULL DEFAULT 1, papelera INTEGER NOT NULL DEFAULT 1,
           usuarios TEXT NOT NULL DEFAULT '[]', creado INTEGER NOT NULL);",
    )
}

pub fn usuario_valido(n: &str) -> bool {
    let mut c = n.chars();
    c.next().is_some_and(|x| x.is_ascii_lowercase()) && n.len() <= 32 && n.chars().all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || x == '-' || x == '_')
}

pub fn compartida_valida(n: &str) -> bool {
    let mut c = n.chars();
    c.next().is_some_and(|x| x.is_ascii_alphanumeric())
        && n.len() <= 40
        && n.chars().all(|x| x.is_ascii_alphanumeric() || x == '-' || x == '_')
        && !RESERVADOS.contains(&n.to_ascii_lowercase().as_str())
}

fn contrasena_valida(p: &str) -> bool {
    (8..=128).contains(&p.chars().count()) && !p.chars().any(|c| c.is_control())
}

// ---------- Lado root (lo llama el ayudante) ----------

fn grupo_gid() -> Option<u32> {
    std::fs::read_to_string("/etc/group").ok()?.lines().find_map(|l| {
        let c: Vec<&str> = l.split(':').collect();
        (c.first() == Some(&GRUPO)).then(|| c.get(2)?.parse().ok()).flatten()
    })
}

/// Usuarios del sistema cuyo grupo principal es `crewdeck-smb`: solo esos se tocan.
fn usuarios_nuestros() -> Vec<String> {
    let Some(g) = grupo_gid() else { return vec![] };
    let mut v: Vec<String> = std::fs::read_to_string("/etc/passwd")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let c: Vec<&str> = l.split(':').collect();
            (c.get(3).and_then(|x| x.parse::<u32>().ok()) == Some(g)).then(|| c[0].to_string())
        })
        .collect();
    v.sort();
    v
}

fn existe_cuenta(n: &str) -> bool {
    std::fs::read_to_string("/etc/passwd").unwrap_or_default().lines().any(|l| l.split(':').next() == Some(n))
}

fn activo() -> bool {
    std::process::Command::new("systemctl").args(["is-active", "--quiet", "smbd"]).status().is_ok_and(|s| s.success())
}

/// ¿Está montado ahora mismo `/mnt/crewdeck/<n>`? (si no, la carpeta estaría en el disco del sistema).
pub fn disco_montado(n: &str) -> bool {
    let punto = format!("{}/{n}", crate::ayudante::BASE_MONTAJES);
    crate::ayudante::nombre_montaje_valido(n) && std::fs::read_to_string("/proc/mounts").unwrap_or_default().lines().any(|l| l.split_whitespace().nth(1) == Some(&punto))
}

/// Ruta real (sin enlaces) de una carpeta compartible: dentro de un disco montado desde el panel y fuera de la papelera.
/// Devuelve también el nombre del disco.
pub(crate) fn ruta_compartible(r: &str) -> Result<(String, String), String> {
    let p = std::fs::canonicalize(r).map_err(|_| format!("No existe: {r}"))?;
    let base = Ruta::new(crate::ayudante::BASE_MONTAJES);
    let rel = p.strip_prefix(base).map_err(|_| "Solo se comparten carpetas de los discos montados desde el panel".to_string())?;
    if rel.components().count() == 0 || rel.components().any(|c| c.as_os_str() == PAPELERA) {
        return Err("Esa carpeta no se puede compartir".into());
    }
    let disco = rel.components().next().map(|c| c.as_os_str().to_string_lossy().to_string()).unwrap_or_default();
    if !disco_montado(&disco) {
        return Err("Ese disco no está montado".into());
    }
    if !p.is_dir() {
        return Err("Solo se comparten carpetas".into());
    }
    // La carpeta de datos de Crewdeck (secretos) nunca puede quedar dentro de lo compartido (todo se sirve como el
    // usuario crewdeck, su dueño).
    if contiene_datos(&p) {
        return Err("Esa carpeta contiene la carpeta de datos de Crewdeck: no se puede compartir".into());
    }
    let s = p.to_string_lossy().to_string();
    if s.chars().any(|c| c.is_control() || c == '%' || c == '\\') {
        return Err("La ruta tiene caracteres que Samba no admite".into());
    }
    Ok((s, disco))
}

/// La carpeta de datos de Crewdeck (del entorno del servicio, como en `main`).
fn dir_datos() -> std::path::PathBuf {
    let d = std::path::PathBuf::from(std::env::var("CREWDECK_DATOS").unwrap_or_else(|_| "/var/lib/crewdeck".into()));
    std::fs::canonicalize(&d).unwrap_or(d)
}

/// ¿La carpeta (ruta real) es, contiene o está dentro de la carpeta de datos de Crewdeck?
fn contiene_datos(p: &Ruta) -> bool {
    let d = dir_datos();
    d.starts_with(p) || p.starts_with(&d)
}

/// La ruta de un recurso en nuestro archivo de Samba.
fn ruta_de_recurso(conf: &str, recurso: &str) -> Option<String> {
    let mut seccion = String::new();
    for l in conf.lines() {
        let l = l.trim();
        if let Some(n) = l.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
            seccion = n.to_string();
        } else if seccion.eq_ignore_ascii_case(recurso) {
            if let Some(r) = l.strip_prefix("path = ") {
                return Some(r.to_string());
            }
        }
    }
    None
}

/// `crewdeck smb-comprobar <disco> [<recurso>]`: lo llama Samba (root preexec, como root) al abrir una carpeta. Falla
/// si el disco no está montado o si la ruta del recurso ya no es la carpeta real que se guardó (alguien la cambió por
/// un enlace, p. ej. hacia la carpeta de datos de Crewdeck, después de compartirla).
pub fn comprobar_al_conectar(args: &[String]) -> bool {
    let Some(disco) = args.first() else { return false };
    if !disco_montado(disco) {
        return false;
    }
    let Some(recurso) = args.get(1) else { return true };
    if !compartida_valida(recurso) {
        return false;
    }
    let Some(ruta) = std::fs::read_to_string(CONF).ok().and_then(|t| ruta_de_recurso(&t, recurso)) else { return false };
    let base = format!("{}/{disco}/", crate::ayudante::BASE_MONTAJES);
    ruta.starts_with(&base) && std::fs::canonicalize(&ruta).is_ok_and(|p| p.to_string_lossy() == ruta.as_str() && !contiene_datos(&p))
}

fn texto_conf(l: &[Value], nuestros: &[String]) -> Result<String, String> {
    let mut s = String::from("# Lo escribe Crewdeck (panel > Compartir). No editar a mano: se reescribe en cada cambio.\n");
    // La carpeta de controladores de impresora (print$, del smb.conf de Ubuntu) no se lista en la red: confunde.
    // Este archivo se incluye al final de smb.conf y Samba junta las secciones repetidas.
    if std::fs::read_to_string("/etc/samba/smb.conf").is_ok_and(|t| t.lines().any(|x| x.trim() == "[print$]")) {
        s.push_str("\n[print$]\n   browseable = no\n");
    }
    let mut vistos = std::collections::HashSet::new();
    for c in l {
        let nombre = c["nombre"].as_str().unwrap_or("");
        if !compartida_valida(nombre) || !vistos.insert(nombre.to_ascii_lowercase()) {
            return Err(format!("Nombre de carpeta compartida no válido o repetido: {nombre}"));
        }
        let (ruta, disco) = ruta_compartible(c["ruta"].as_str().unwrap_or(""))?;
        let usuarios: Vec<&str> = c["usuarios"].as_array().map(|u| u.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
        if let Some(u) = usuarios.iter().find(|u| !usuario_valido(u) || !nuestros.iter().any(|n| n == *u)) {
            return Err(format!("El usuario SMB «{u}» no existe"));
        }
        s.push_str(&bloque(nombre, &ruta, &disco, &usuarios, c));
    }
    Ok(s)
}

/// La sección de Samba de una carpeta ya validada (ruta real, disco montado y usuarios que existen).
fn bloque(nombre: &str, ruta: &str, disco: &str, usuarios: &[&str], c: &Value) -> String {
    let mut s = String::new();
    let lectura = c["solo_lectura"].as_bool().unwrap_or(true);
    let visible = c["visible"].as_bool().unwrap_or(true);
    s.push_str(&format!("\n[{nombre}]\n   path = {ruta}\n   comment = Crewdeck\n"));
    s.push_str(&format!("   browseable = {}\n   read only = {}\n", if visible { "yes" } else { "no" }, if lectura { "yes" } else { "no" }));
    // Sin usuarios no entra nadie (nunca invitados).
    s.push_str(&format!("   guest ok = no\n   valid users = {}\n", if usuarios.is_empty() { "nadie-crewdeck".to_string() } else { usuarios.join(" ") }));
    // La papelera se oculta (no se veta): quien muestre los archivos ocultos puede entrar a recuperar algo.
    s.push_str(&format!("   hide files = /{PAPELERA}/\n"));
    // Todo se escribe como el usuario crewdeck: lo mismo que ve el explorador y los permisos del disco.
    // Si al conectar el disco no está montado, Samba no abre la carpeta (no escribe en el disco del sistema).
    // %S es el nombre del recurso (validado: letras, números, - y _), así smb-comprobar vuelve a mirar su ruta.
    s.push_str(&format!("   root preexec = /usr/local/bin/crewdeck smb-comprobar {disco} %S\n   root preexec close = yes\n"));
    // Sin seguir enlaces dentro del recurso: un enlace no puede sacar a nadie de la carpeta compartida.
    s.push_str("   follow symlinks = no\n   wide links = no\n");
    s.push_str("   force user = crewdeck\n   force group = crewdeck\n   create mask = 0664\n   directory mask = 2775\n");
    let uso = c["uso"].as_str().unwrap_or("normal");
    if uso == "timemachine" {
        // Time Machine (DISENO §5.28): fruit con los metadatos en streams; Samba la anuncia por avahi si está.
        s.push_str("   vfs objects = catia fruit streams_xattr\n   fruit:metadata = stream\n   fruit:time machine = yes\n");
        if let Some(g) = c["max_gb"].as_i64().filter(|g| (10..=100_000).contains(g)) {
            s.push_str(&format!("   fruit:time machine max size = {g}G\n"));
        }
    }
    if uso == "normal" && c["papelera"].as_bool().unwrap_or(true) && !lectura {
        s.push_str(&format!(
            "   vfs objects = recycle\n   recycle:repository = {PAPELERA}/smb-%U\n   recycle:keeptree = yes\n   recycle:versions = yes\n   recycle:touch = yes\n   recycle:directory_mode = 2775\n"
        ));
    }
    s
}

fn asegurar_include() -> Result<(), String> {
    let actual = std::fs::read_to_string(SMB_CONF).map_err(|_| "Samba no está instalado (falta /etc/samba/smb.conf)".to_string())?;
    let linea = format!("include = {CONF}");
    if actual.lines().any(|l| l.trim() == linea) {
        return Ok(());
    }
    let copia = format!("{SMB_CONF}.antes-crewdeck");
    if !Ruta::new(&copia).exists() {
        std::fs::write(&copia, &actual).map_err(|e| e.to_string())?;
    }
    // Al final: el archivo incluido empieza con su propia sección, así no se mezcla con la última del smb.conf.
    let nuevo = format!("{}{}\n# Carpetas compartidas desde Crewdeck\n{linea}\n", actual, if actual.ends_with('\n') { "" } else { "\n" });
    std::fs::write(SMB_CONF, nuevo).map_err(|e| e.to_string())
}

const AVAHI_TM: &str = "/etc/avahi/services/crewdeck-timemachine.service";

/// El servicio de avahi que anuncia las carpetas Time Machine (`_adisk._tcp`). None si no hay ninguna.
/// Los nombres ya pasaron por `compartida_valida` (letras, números, - y _), así que no hace falta escapar XML.
pub(crate) fn texto_avahi_tm(l: &[Value]) -> Option<String> {
    let tm: Vec<&str> = l.iter().filter(|c| c["uso"].as_str() == Some("timemachine")).filter_map(|c| c["nombre"].as_str()).filter(|n| compartida_valida(n)).collect();
    if tm.is_empty() {
        return None;
    }
    let discos: String = tm.iter().enumerate().map(|(i, n)| format!("    <txt-record>dk{i}=adVN={n},adVF=0x82</txt-record>\n")).collect();
    Some(format!(
        "<?xml version=\"1.0\" standalone='no'?>\n<!DOCTYPE service-group SYSTEM \"avahi-service.dtd\">\n<!-- Lo escribe Crewdeck mientras haya carpetas Time Machine. No editar a mano. -->\n<service-group>\n  <name replace-wildcards=\"yes\">%h</name>\n  <service>\n    <type>_adisk._tcp</type>\n    <port>9</port>\n    <txt-record>sys=waMa=0,adVF=0x100</txt-record>\n{discos}  </service>\n</service-group>\n"
    ))
}

/// Escribe o borra el anuncio. Sin avahi instalado no hace nada (la carpeta de servicios no existe).
fn anunciar_time_machine(l: &[Value]) -> Result<(), String> {
    let dir = Ruta::new("/etc/avahi/services");
    match texto_avahi_tm(l) {
        Some(t) if dir.is_dir() => {
            if std::fs::read_to_string(AVAHI_TM).is_ok_and(|x| x == t) {
                return Ok(());
            }
            let tmp = format!("{AVAHI_TM}.nuevo");
            std::fs::write(&tmp, t).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, AVAHI_TM).map_err(|e| e.to_string())
        }
        Some(_) => Ok(()),
        None => match std::fs::remove_file(AVAHI_TM) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        },
    }
}

fn orden(prog: &str, args: &[&str], entrada: Option<&str>) -> Result<String, String> {
    crate::ayudante::orden(prog, args, entrada)
}

pub fn atender_root(accion: &str, a: &Value) -> Result<Value, String> {
    match accion {
        "smb_estado" => Ok(json!({
            "instalado": Ruta::new("/usr/sbin/smbd").exists(),
            "activo": activo(),
            "usuarios": usuarios_nuestros(),
        })),
        "smb_usuario" => {
            let n = a["nombre"].as_str().unwrap_or("");
            let p = a["contrasena"].as_str().unwrap_or("");
            if !usuario_valido(n) || !contrasena_valida(p) {
                return Err("Nombre (minúsculas, números, - y _) o contraseña (8 a 128 caracteres) no válidos".into());
            }
            if !Ruta::new("/usr/bin/smbpasswd").exists() {
                return Err("Samba no está instalado".into());
            }
            if grupo_gid().is_none() {
                orden("groupadd", &["--system", GRUPO], None)?;
            }
            let nuevo = !existe_cuenta(n);
            if nuevo {
                orden("useradd", &["--system", "--no-create-home", "--home-dir", "/nonexistent", "--shell", "/usr/sbin/nologin", "--gid", GRUPO, "--comment", "Usuario SMB de Crewdeck", n], None)?;
            } else if !usuarios_nuestros().iter().any(|x| x == n) {
                return Err("Ese nombre ya es una cuenta del sistema: elige otro".into());
            }
            if let Err(m) = orden("smbpasswd", &["-s", "-a", n], Some(&format!("{p}\n{p}\n"))) {
                if nuevo {
                    let _ = orden("userdel", &[n], None);
                }
                return Err(m);
            }
            let _ = orden("smbpasswd", &["-e", n], None);
            Ok(json!({ "nombre": n, "nuevo": nuevo }))
        }
        "smb_usuario_quitar" => {
            let n = a["nombre"].as_str().unwrap_or("");
            if !usuario_valido(n) || !usuarios_nuestros().iter().any(|x| x == n) {
                return Err("Ese usuario SMB no existe".into());
            }
            let _ = orden("smbpasswd", &["-x", n], None);
            orden("userdel", &[n], None)?;
            Ok(json!({ "nombre": n }))
        }
        "smb_aplicar" => {
            let l = a["compartidas"].as_array().cloned().unwrap_or_default();
            let texto = texto_conf(&l, &usuarios_nuestros())?;
            if !Ruta::new("/usr/sbin/smbd").exists() {
                return Err("Samba no está instalado".into());
            }
            asegurar_include()?;
            let anterior = std::fs::read_to_string(CONF).ok();
            let tmp = format!("{CONF}.nuevo");
            std::fs::write(&tmp, &texto).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, CONF).map_err(|e| e.to_string())?;
            // testparm comprueba todo el smb.conf; si falla, se deja lo de antes.
            if let Err(m) = orden("testparm", &["-s", "--suppress-prompt"], None) {
                match anterior {
                    Some(t) => std::fs::write(CONF, t).map_err(|e| e.to_string())?,
                    None => std::fs::remove_file(CONF).map_err(|e| e.to_string())?,
                }
                return Err(format!("Samba no aceptó la configuración: {m}"));
            }
            if !l.is_empty() && !activo() {
                orden("systemctl", &["enable", "--now", "smbd"], None)?;
            } else if activo() {
                let _ = orden("smbcontrol", &["smbd", "reload-config"], None);
            }
            // Con Samba encendido, que el equipo aparezca en «Red» de Windows (wsdd2 va atado a smbd).
            if activo() && Ruta::new("/usr/lib/systemd/system/wsdd2.service").exists() {
                let encendido = std::process::Command::new("systemctl").args(["is-active", "--quiet", "wsdd2"]).status().is_ok_and(|s| s.success());
                if !encendido {
                    let _ = orden("systemctl", &["enable", "--now", "wsdd2"], None);
                }
            }
            // Con el cortafuegos activo, que lo compartido se siga viendo en la red.
            if activo() {
                crate::cortafuegos::abrir_smb_si_activo();
            }
            // Que los Mac encuentren solas las carpetas Time Machine (encargo 55b, lo que faltó del 54).
            if let Err(m) = anunciar_time_machine(&l) {
                eprintln!("Avahi: no se pudo anunciar Time Machine: {m}");
            }
            Ok(json!({ "compartidas": l.len(), "activo": activo() }))
        }
        _ => Err("Acción desconocida".into()),
    }
}

// ---------- Lado del núcleo (API) ----------

const ESPERA: Duration = Duration::from_secs(60);

fn fila(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    let usuarios: String = r.get(7)?;
    let uso: String = r.get(9)?;
    Ok(json!({
        "id": r.get::<_, i64>(0)?, "nombre": r.get::<_, String>(1)?, "fuente": r.get::<_, String>(2)?, "ruta": r.get::<_, String>(3)?,
        "solo_lectura": r.get::<_, bool>(4)?, "visible": r.get::<_, bool>(5)?, "papelera": r.get::<_, bool>(6)?,
        "usuarios": serde_json::from_str::<Value>(&usuarios).unwrap_or(json!([])), "creado": r.get::<_, i64>(8)?,
        "uso": uso, "max_gb": r.get::<_, Option<i64>>(10)?, "aviso_dias": r.get::<_, i64>(11)?,
    }))
}

pub(crate) fn todas(e: &Estado) -> Vec<Value> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare("SELECT id,nombre,fuente,ruta,solo_lectura,visible,papelera,usuarios,creado,uso,max_gb,aviso_dias FROM smb_compartidas ORDER BY nombre") else { return vec![] };
    let v = q.query_map([], fila).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
    v
}

fn ayudante_err(m: String) -> crate::api::Error {
    let st = if m.contains("no está en marcha") || m.contains("tardó") { StatusCode::SERVICE_UNAVAILABLE } else { StatusCode::BAD_REQUEST };
    error(st, &m)
}

/// Vuelve a escribir la configuración (al arrancar, al montar y tras desmontar). Sin carpetas compartidas no hace nada.
/// También pone al día NFS (encargo 55b), que usa las mismas carpetas de los discos.
pub async fn reaplicar(e: &Estado, sin_disco: Option<&str>) -> Result<(), String> {
    let nfs = crate::nfs::reaplicar(e, sin_disco).await.map_err(|m| format!("NFS: {m}"));
    if todas(e).is_empty() || !crate::ayudante::disponible() {
        return nfs;
    }
    aplicar_sin(e, sin_disco).await.map(|_| ()).map_err(|x| x.1)?;
    nfs
}

async fn aplicar(e: &Estado) -> R<Value> {
    aplicar_sin(e, None).await
}

/// Usuarios SMB que nombran las carpetas compartidas y no existen en este equipo (p. ej. tras restaurar en otro servidor).
pub async fn usuarios_que_faltan(e: &Estado) -> Vec<String> {
    let Ok(st) = crate::ayudante::pedir("smb_estado", json!({}), ESPERA).await else { return vec![] };
    let existen: Vec<&str> = st["usuarios"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
    let mut faltan: Vec<String> = todas(e).iter().flat_map(|c| c["usuarios"].as_array().cloned().unwrap_or_default()).filter_map(|u| u.as_str().map(String::from)).filter(|u| !existen.contains(&u.as_str())).collect();
    faltan.sort();
    faltan.dedup();
    faltan
}

/// Manda al ayudante la lista completa (con la ruta real de cada una). Las que ya no existen (disco desmontado) se omiten,
/// y también las del disco `sin_disco` (a punto de desmontarse: así Samba lo suelta).
async fn aplicar_sin(e: &Estado, sin_disco: Option<&str>) -> R<Value> {
    // Usuarios SMB que existen en este equipo: tras restaurar un respaldo en otro servidor pueden faltar
    // (las contraseñas no viajan). Se quitan de la lista al aplicar, sin olvidarlos: al crearlos de nuevo, recuperan el acceso.
    let existen: Vec<String> = crate::ayudante::pedir("smb_estado", json!({}), ESPERA)
        .await
        .ok()
        .and_then(|v| v["usuarios"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()))
        .unwrap_or_default();
    let mut l = vec![];
    for c in todas(e) {
        if sin_disco.is_some_and(|d| c["fuente"].as_str() == Some(&format!("disco:{d}"))) {
            continue;
        }
        if let Ok(p) = crate::archivos::ruta_real(e, c["fuente"].as_str().unwrap_or(""), c["ruta"].as_str().unwrap_or("")) {
            let mut x = c.clone();
            x["ruta"] = json!(p.to_string_lossy());
            let u: Vec<Value> = c["usuarios"].as_array().into_iter().flatten().filter(|u| u.as_str().is_some_and(|u| existen.iter().any(|n| n == u))).cloned().collect();
            x["usuarios"] = json!(u);
            l.push(x);
        }
    }
    crate::ayudante::pedir("smb_aplicar", json!({ "compartidas": l }), ESPERA).await.map_err(ayudante_err)
}

pub async fn estado(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let disponible = crate::ayudante::disponible();
    let st = if disponible { crate::ayudante::pedir("smb_estado", json!({}), ESPERA).await.ok() } else { None };
    let compartidas: Vec<Value> = todas(&e)
        .into_iter()
        .map(|mut c| {
            let real = crate::archivos::ruta_real(&e, c["fuente"].as_str().unwrap_or(""), c["ruta"].as_str().unwrap_or(""));
            c["disponible"] = json!(real.is_ok());
            c
        })
        .collect();
    let equipo = crate::sistema::nombre_equipo();
    Ok(Json(json!({
        "ayudante": disponible,
        "instalado": st.as_ref().map(|s| s["instalado"].clone()).unwrap_or(json!(false)),
        "activo": st.as_ref().map(|s| s["activo"].clone()).unwrap_or(json!(false)),
        "usuarios": st.as_ref().map(|s| s["usuarios"].clone()).unwrap_or(json!([])),
        "compartidas": compartidas,
        "direccion": format!("\\\\{equipo}"),
        "direccion_mac": format!("smb://{equipo}.local"),
        "avahi": hay_avahi(),
    })))
}

#[derive(Deserialize)]
pub struct Usuario {
    nombre: String,
    contrasena: String,
}

/// Crea un usuario SMB o le cambia la contraseña.
pub async fn poner_usuario(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Usuario>) -> R<(StatusCode, Json<Value>)> {
    admin(&e, &h)?;
    if !usuario_valido(&p.nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "Nombre no válido: minúsculas, números, - y _ (hasta 32), empezando por letra"));
    }
    if !contrasena_valida(&p.contrasena) {
        return Err(error(StatusCode::BAD_REQUEST, "La contraseña debe tener entre 8 y 128 caracteres"));
    }
    let r = crate::ayudante::pedir("smb_usuario", json!({ "nombre": p.nombre, "contrasena": p.contrasena }), ESPERA).await.map_err(ayudante_err)?;
    let nuevo = r["nuevo"].as_bool().unwrap_or(false);
    // Si alguna carpeta ya lo nombraba (p. ej. tras restaurar un respaldo), recupera el acceso ahora.
    if nuevo && todas(&e).iter().any(|c| c["usuarios"].as_array().is_some_and(|u| u.iter().any(|x| x.as_str() == Some(p.nombre.as_str())))) {
        let _ = reaplicar(&e, None).await;
    }
    Ok((if nuevo { StatusCode::CREATED } else { StatusCode::OK }, Json(json!({ "nombre": p.nombre, "nuevo": nuevo }))))
}

pub async fn quitar_usuario(State(e): State<Estado>, h: HeaderMap, Path(nombre): Path<String>) -> R<Json<Value>> {
    admin(&e, &h)?;
    if !usuario_valido(&nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "Nombre no válido"));
    }
    // Primero se le quita de las carpetas (si no, Samba lo seguiría nombrando).
    let cambiadas = {
        let mut n = 0;
        for c in todas(&e) {
            let mut u: Vec<String> = serde_json::from_value(c["usuarios"].clone()).unwrap_or_default();
            let antes = u.len();
            u.retain(|x| *x != nombre);
            if u.len() != antes {
                let _ = e.0.datos.c().execute("UPDATE smb_compartidas SET usuarios=?1 WHERE id=?2", params![json!(u).to_string(), c["id"].as_i64()]);
                n += 1;
            }
        }
        n
    };
    if cambiadas > 0 {
        aplicar(&e).await?;
    }
    crate::ayudante::pedir("smb_usuario_quitar", json!({ "nombre": nombre }), ESPERA).await.map_err(ayudante_err)?;
    Ok(Json(json!({ "nombre": nombre, "carpetas_cambiadas": cambiadas })))
}

/// Con avahi-daemon, Samba anuncia las carpetas (y las de Time Machine) en la red local.
pub fn hay_avahi() -> bool {
    ["/usr/sbin/avahi-daemon", "/sbin/avahi-daemon"].iter().any(|p| Ruta::new(p).exists())
}

#[derive(Deserialize)]
pub struct Compartida {
    nombre: String,
    fuente: String,
    #[serde(default)]
    ruta: String,
    #[serde(default)]
    solo_lectura: bool,
    #[serde(default = "si")]
    visible: bool,
    #[serde(default = "si")]
    papelera: bool,
    #[serde(default)]
    usuarios: Vec<String>,
    /// `normal`, `timemachine` (Mac) o `computadoras` (Windows y Linux): DISENO §5.28.
    #[serde(default = "normal")]
    uso: String,
    #[serde(default)]
    max_gb: Option<i64>,
    #[serde(default = "siete")]
    aviso_dias: i64,
}

fn si() -> bool {
    true
}
fn normal() -> String {
    "normal".into()
}
fn siete() -> i64 {
    7
}

pub const USOS: [&str; 3] = ["normal", "timemachine", "computadoras"];

/// Reglas de las carpetas de respaldo de computadoras (sin tocar disco ni base): las prueban las pruebas del núcleo.
fn validar_uso(p: &mut Compartida) -> Result<(), &'static str> {
    if !USOS.contains(&p.uso.as_str()) {
        return Err("Uso no válido");
    }
    if p.uso == "normal" {
        p.max_gb = None;
        return Ok(());
    }
    if p.solo_lectura {
        return Err("Una carpeta de respaldos tiene que ser de lectura y escritura");
    }
    if p.usuarios.is_empty() {
        return Err("Elige al menos un usuario SMB: con él se conecta la computadora");
    }
    if p.uso == "timemachine" {
        if p.max_gb.is_some_and(|g| !(10..=100_000).contains(&g)) {
            return Err("El tamaño máximo va de 10 a 100 000 GB (o vacío, sin límite)");
        }
    } else {
        p.max_gb = None;
    }
    if !(0..=365).contains(&p.aviso_dias) {
        return Err("Los días para avisar van de 0 (nunca) a 365");
    }
    // Los programas de respaldo borran versiones viejas: la papelera solo gastaría espacio.
    p.papelera = false;
    Ok(())
}

fn validar(e: &Estado, p: &mut Compartida) -> R<String> {
    validar_uso(p).map_err(|m| error(StatusCode::BAD_REQUEST, m))?;
    if !compartida_valida(&p.nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "Nombre en la red no válido: letras, números, - y _ (hasta 40)"));
    }
    if !p.fuente.starts_with("disco:") {
        return Err(error(StatusCode::BAD_REQUEST, "Solo se comparten carpetas de discos montados desde el panel"));
    }
    if let Some(u) = p.usuarios.iter().find(|u| !usuario_valido(u)) {
        return Err(error(StatusCode::BAD_REQUEST, &format!("Usuario no válido: {u}")));
    }
    let real = crate::archivos::ruta_real(e, &p.fuente, &p.ruta)?;
    if !real.is_dir() {
        return Err(error(StatusCode::BAD_REQUEST, "Solo se comparten carpetas"));
    }
    // Se guarda la ruta relativa normalizada (la que ve el explorador).
    let base = crate::archivos::ruta_real(e, &p.fuente, "/")?;
    Ok(format!("/{}", real.strip_prefix(&base).unwrap_or(Ruta::new("")).to_string_lossy()))
}

pub async fn crear(State(e): State<Estado>, h: HeaderMap, Json(mut p): Json<Compartida>) -> R<(StatusCode, Json<Value>)> {
    admin(&e, &h)?;
    let ruta = validar(&e, &mut p)?;
    let ahora = crate::datos::ahora();
    let id = {
        let c = e.0.datos.c();
        c.execute(
            "INSERT INTO smb_compartidas (nombre,fuente,ruta,solo_lectura,visible,papelera,usuarios,creado,uso,max_gb,aviso_dias) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![p.nombre, p.fuente, ruta, p.solo_lectura, p.visible, p.papelera, json!(p.usuarios).to_string(), ahora, p.uso, p.max_gb, p.aviso_dias],
        )
        .map_err(|_| error(StatusCode::CONFLICT, "Ya hay una carpeta compartida con ese nombre"))?;
        c.last_insert_rowid()
    };
    if let Err(x) = aplicar(&e).await {
        let _ = e.0.datos.c().execute("DELETE FROM smb_compartidas WHERE id=?1", [id]);
        return Err(x);
    }
    Ok((StatusCode::CREATED, Json(json!({ "id": id, "nombre": p.nombre, "ruta": ruta }))))
}

pub async fn cambiar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(mut p): Json<Compartida>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let ruta = validar(&e, &mut p)?;
    let antes = todas(&e).into_iter().find(|c| c["id"] == id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa carpeta compartida no existe"))?;
    e.0.datos
        .c()
        .execute(
            "UPDATE smb_compartidas SET nombre=?1,fuente=?2,ruta=?3,solo_lectura=?4,visible=?5,papelera=?6,usuarios=?7,uso=?9,max_gb=?10,aviso_dias=?11 WHERE id=?8",
            params![p.nombre, p.fuente, ruta, p.solo_lectura, p.visible, p.papelera, json!(p.usuarios).to_string(), id, p.uso, p.max_gb, p.aviso_dias],
        )
        .map_err(|_| error(StatusCode::CONFLICT, "Ya hay una carpeta compartida con ese nombre"))?;
    if let Err(x) = aplicar(&e).await {
        let _ = e.0.datos.c().execute(
            "UPDATE smb_compartidas SET nombre=?1,fuente=?2,ruta=?3,solo_lectura=?4,visible=?5,papelera=?6,usuarios=?7,uso=?9,max_gb=?10,aviso_dias=?11 WHERE id=?8",
            params![antes["nombre"].as_str(), antes["fuente"].as_str(), antes["ruta"].as_str(), antes["solo_lectura"].as_bool(), antes["visible"].as_bool(), antes["papelera"].as_bool(), antes["usuarios"].to_string(), id, antes["uso"].as_str(), antes["max_gb"].as_i64(), antes["aviso_dias"].as_i64()],
        );
        return Err(x);
    }
    Ok(Json(json!({ "id": id, "nombre": p.nombre, "ruta": ruta })))
}

pub async fn quitar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let n = e.0.datos.c().execute("DELETE FROM smb_compartidas WHERE id=?1", [id]).unwrap_or(0);
    if n == 0 {
        return Err(error(StatusCode::NOT_FOUND, "Esa carpeta compartida no existe"));
    }
    aplicar(&e).await?;
    Ok(Json(json!({ "id": id, "quitada": true })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn anuncio_de_time_machine() {
        assert_eq!(texto_avahi_tm(&[json!({ "nombre": "Fotos", "uso": "normal" })]), None);
        assert_eq!(texto_avahi_tm(&[]), None);
        let t = texto_avahi_tm(&[json!({ "nombre": "Macs", "uso": "timemachine" }), json!({ "nombre": "Fotos", "uso": "normal" }), json!({ "nombre": "Mac-de-Ana", "uso": "timemachine" })]).unwrap();
        assert!(t.contains("<type>_adisk._tcp</type>") && t.contains("sys=waMa=0,adVF=0x100"));
        assert!(t.contains("dk0=adVN=Macs,adVF=0x82") && t.contains("dk1=adVN=Mac-de-Ana,adVF=0x82") && !t.contains("Fotos") && !t.contains("dk2"));
        // Samba ya anuncia _smb y _device-info: repetirlos hace que avahi descarte el grupo entero (visto en la VM).
        assert!(!t.contains("_smb._tcp") && !t.contains("_device-info"));
        // Un nombre que no pasaría la validación no entra (ni rompe el XML).
        assert_eq!(texto_avahi_tm(&[json!({ "nombre": "<x>", "uso": "timemachine" })]), None);
    }

    #[test]
    fn recurso_y_enlaces() {
        let conf = "# x\n[Fotos]\n   path = /mnt/crewdeck/datos/fotos\n[obra]\n   path = /mnt/crewdeck/datos/obra\n";
        assert_eq!(ruta_de_recurso(conf, "fotos").as_deref(), Some("/mnt/crewdeck/datos/fotos"));
        assert_eq!(ruta_de_recurso(conf, "obra").as_deref(), Some("/mnt/crewdeck/datos/obra"));
        assert_eq!(ruta_de_recurso(conf, "otra"), None);
        let b = bloque("Fotos", "/mnt/crewdeck/datos/fotos", "datos", &["ana"], &json!({}));
        assert!(b.contains("smb-comprobar datos %S") && b.contains("follow symlinks = no") && b.contains("wide links = no"));
        assert!(contiene_datos(Ruta::new("/")) && contiene_datos(&dir_datos().join("secretos")) && !contiene_datos(Ruta::new("/mnt/crewdeck/datos/fotos")));
    }

    #[test]
    fn nombres() {
        assert!(usuario_valido("ana") && usuario_valido("tv-sala_2"));
        assert!(!usuario_valido("Ana") && !usuario_valido("1ana") && !usuario_valido("a b") && !usuario_valido(""));
        assert!(compartida_valida("Fotos") && compartida_valida("pelis_2"));
        assert!(!compartida_valida("homes") && !compartida_valida("IPC$") && !compartida_valida("a]b") && !compartida_valida("a\nb"));
        assert!(contrasena_valida("ocho1234") && !contrasena_valida("corta") && !contrasena_valida("con\nsalto"));
    }

    #[test]
    fn conf_rechaza_fuera_y_usuarios_ajenos() {
        let fuera = json!([{ "nombre": "x", "ruta": "/etc", "usuarios": [] }]);
        assert!(texto_conf(fuera.as_array().unwrap(), &[]).is_err());
        let vacia = texto_conf(&[], &[]).unwrap();
        assert!(!vacia.contains('['));
    }

    #[test]
    fn time_machine_y_computadoras() {
        let tm = bloque("Mac", "/mnt/crewdeck/datos/mac", "datos", &["ana"], &json!({ "solo_lectura": false, "papelera": true, "uso": "timemachine", "max_gb": 500 }));
        assert!(tm.contains("fruit:time machine = yes") && tm.contains("fruit:time machine max size = 500G") && tm.contains("vfs objects = catia fruit streams_xattr"));
        assert!(!tm.contains("recycle"), "Time Machine sin papelera");
        let sin = bloque("Mac", "/mnt/crewdeck/datos/mac", "datos", &["ana"], &json!({ "solo_lectura": false, "uso": "timemachine", "max_gb": null }));
        assert!(sin.contains("fruit:time machine = yes") && !sin.contains("max size"));
        let pc = bloque("PCs", "/mnt/crewdeck/datos/pcs", "datos", &["ana"], &json!({ "solo_lectura": false, "papelera": true, "uso": "computadoras" }));
        assert!(!pc.contains("fruit") && !pc.contains("recycle") && pc.contains("valid users = ana"));
        let normal = bloque("Fotos", "/mnt/crewdeck/datos/fotos", "datos", &["ana"], &json!({ "solo_lectura": false, "papelera": true }));
        assert!(normal.contains("vfs objects = recycle") && !normal.contains("fruit"));
    }

    fn pedido(uso: &str) -> Compartida {
        Compartida { nombre: "x".into(), fuente: "disco:datos".into(), ruta: "/".into(), solo_lectura: false, visible: true, papelera: true, usuarios: vec!["ana".into()], uso: uso.into(), max_gb: Some(500), aviso_dias: 7 }
    }

    #[test]
    fn reglas_de_uso() {
        let mut p = pedido("timemachine");
        assert!(validar_uso(&mut p).is_ok() && !p.papelera && p.max_gb == Some(500));
        let mut p = pedido("computadoras");
        assert!(validar_uso(&mut p).is_ok() && p.max_gb.is_none() && !p.papelera);
        let mut p = pedido("normal");
        assert!(validar_uso(&mut p).is_ok() && p.papelera && p.max_gb.is_none());
        let mut p = pedido("timemachine");
        p.max_gb = Some(5);
        assert!(validar_uso(&mut p).is_err());
        let mut p = pedido("timemachine");
        p.solo_lectura = true;
        assert!(validar_uso(&mut p).is_err());
        let mut p = pedido("computadoras");
        p.usuarios.clear();
        assert!(validar_uso(&mut p).is_err());
        let mut p = pedido("otra");
        assert!(validar_uso(&mut p).is_err());
        let mut p = pedido("computadoras");
        p.aviso_dias = 400;
        assert!(validar_uso(&mut p).is_err());
    }
}
