//! Equipos por SSH (DISENO §5.5 y §5.23), incluido **este servidor** (decisión del proyecto, 2026-12-16):
//! la persona escribe usuario y contraseña **una vez**; Crewdeck instala su propia llave SSH en ese usuario y
//! **no guarda la contraseña**. Desde entonces entra solo con la llave (secretos/ssh, 600). La terminal del servidor
//! es una conexión SSH al propio equipo, con los permisos de ese usuario.

use crate::api::{admin, error, Estado, R};
use axum::extract::{Path, Query, State};
use axum::extract::ws::WebSocketUpgrade;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path as Ruta, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS equipos (
           id INTEGER PRIMARY KEY, nombre TEXT NOT NULL UNIQUE COLLATE NOCASE, host TEXT NOT NULL, puerto INTEGER NOT NULL,
           usuario TEXT NOT NULL, local INTEGER NOT NULL DEFAULT 0, huella TEXT, creado INTEGER NOT NULL);",
    )
}

fn dir_ssh(datos: &Ruta) -> PathBuf {
    datos.join("secretos").join("ssh")
}
fn llave(datos: &Ruta) -> PathBuf {
    dir_ssh(datos).join("id_ed25519")
}
fn conocidos(datos: &Ruta) -> PathBuf {
    dir_ssh(datos).join("known_hosts")
}

pub(crate) fn host_valido(h: &str) -> bool {
    (1..=253).contains(&h.len()) && !h.starts_with('-') && h.chars().all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c))
}
pub(crate) fn usuario_valido(u: &str) -> bool {
    let mut c = u.chars();
    c.next().is_some_and(|x| x.is_ascii_lowercase() || x == '_') && u.len() <= 32 && u.chars().all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || x == '_' || x == '-')
}

/// Crea la llave de Crewdeck si no existe. Devuelve la línea pública.
async fn preparar_llave(datos: &Ruta) -> Result<String, String> {
    use std::os::unix::fs::PermissionsExt;
    let d = dir_ssh(datos);
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
    let k = llave(datos);
    if !k.exists() {
        let comentario = format!("crewdeck@{}", crate::sistema::nombre_equipo());
        let o = tokio::process::Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", &comentario, "-f"])
            .arg(&k)
            .output()
            .await
            .map_err(|_| "Falta ssh-keygen (paquete openssh-client)".to_string())?;
        if !o.status.success() {
            return Err("No se pudo crear la llave SSH de Crewdeck".into());
        }
    }
    let _ = std::fs::set_permissions(&k, std::fs::Permissions::from_mode(0o600));
    std::fs::read_to_string(k.with_extension("pub")).map(|s| s.trim().to_string()).map_err(|e| e.to_string())
}

/// Opciones comunes: sin configuración del sistema, con nuestra llave y nuestros host conocidos.
pub(crate) fn opciones(datos: &Ruta, puerto: u16, nueva: bool) -> Vec<String> {
    let mut v: Vec<String> = vec![
        "-F".into(), "/dev/null".into(),
        "-i".into(), llave(datos).to_string_lossy().into(),
        "-o".into(), "IdentitiesOnly=yes".into(),
        "-o".into(), format!("UserKnownHostsFile={}", conocidos(datos).display()),
        "-o".into(), format!("StrictHostKeyChecking={}", if nueva { "accept-new" } else { "yes" }),
        "-o".into(), "ConnectTimeout=10".into(),
        "-o".into(), "ServerAliveInterval=30".into(),
        "-p".into(), puerto.to_string(),
    ];
    v.shrink_to_fit();
    v
}

/// Tubería con `texto` y un salto de línea ya escritos (cabe de sobra en el búfer). Devuelve el extremo de lectura.
fn tuberia_con(texto: &str) -> Result<i32, String> {
    extern "C" {
        fn pipe2(fds: *mut i32, flags: i32) -> i32;
        fn write(fd: i32, b: *const std::ffi::c_void, n: usize) -> isize;
        fn close(fd: i32) -> i32;
    }
    let mut f = [0i32; 2];
    if unsafe { pipe2(f.as_mut_ptr(), 0o2000000) } != 0 {
        return Err("No se pudo crear la tubería".into());
    }
    let b = format!("{texto}\n");
    let n = unsafe { write(f[1], b.as_ptr() as *const std::ffi::c_void, b.len()) };
    unsafe { close(f[1]) };
    if n != b.len() as isize {
        unsafe { close(f[0]) };
        return Err("No se pudo pasar la contraseña".into());
    }
    Ok(f[0])
}

struct Cierre(i32);
impl Drop for Cierre {
    fn drop(&mut self) {
        extern "C" {
            fn close(fd: i32) -> i32;
        }
        unsafe { close(self.0) };
    }
}

async fn ssh(datos: &Ruta, host: &str, puerto: u16, usuario: &str, remoto: &str, entrada: Option<&str>, contrasena: Option<&str>) -> Result<String, (i32, String)> {
    ssh_t(datos, host, puerto, usuario, remoto, entrada, contrasena, 30, false).await
}

#[allow(clippy::too_many_arguments)]
/// `nueva`: con la llave, acepta la huella de un equipo que aún no conoce (como al vincular con contraseña).
async fn ssh_t(datos: &Ruta, host: &str, puerto: u16, usuario: &str, remoto: &str, entrada: Option<&str>, contrasena: Option<&str>, seg: u64, nueva: bool) -> Result<String, (i32, String)> {
    use tokio::io::AsyncWriteExt;
    let mut _cierre: Option<Cierre> = None;
    let mut cmd = if let Some(c) = contrasena {
        // sshpass lee la contraseña de una tubería (descriptor 10): ni en la línea de órdenes ni en el entorno (root
        // leería /proc/<pid>/environ).
        let mut x = tokio::process::Command::new("sshpass");
        let r = tuberia_con(c).map_err(|m| (255, m))?;
        x.arg("-d").arg("10").arg("ssh");
        unsafe {
            x.pre_exec(move || {
                extern "C" {
                    fn dup2(a: i32, b: i32) -> i32;
                    fn fcntl(fd: i32, cmd: i32, arg: i32) -> i32;
                }
                if r == 10 {
                    fcntl(10, 2, 0);
                } else if dup2(r, 10) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        // El extremo de lectura se cierra en este proceso al terminar (el hijo ya tiene su copia).
        _cierre = Some(Cierre(r));
        x.args(opciones(datos, puerto, true));
        x.args(["-o", "PubkeyAuthentication=no", "-o", "PreferredAuthentications=password,keyboard-interactive", "-o", "NumberOfPasswordPrompts=1"]);
        x
    } else {
        let mut x = tokio::process::Command::new("ssh");
        x.args(opciones(datos, puerto, nueva));
        x.args(["-o", "BatchMode=yes"]);
        x
    };
    cmd.arg(format!("{usuario}@{host}")).arg("--").arg(remoto).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let mut h = cmd.spawn().map_err(|_| (-1, if contrasena.is_some() { "Falta sshpass en este equipo (reinstala Crewdeck)".to_string() } else { "Falta ssh (paquete openssh-client)".to_string() }))?;
    if let Some(mut si) = h.stdin.take() {
        if let Some(t) = entrada {
            let _ = si.write_all(t.as_bytes()).await;
            let _ = si.write_all(b"\n").await;
        }
    }
    let o = tokio::time::timeout(Duration::from_secs(seg), h.wait_with_output()).await.map_err(|_| (-1, "El equipo tardó demasiado en responder".to_string()))?.map_err(|e| (-1, e.to_string()))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).to_string())
    } else {
        let err = String::from_utf8_lossy(&o.stderr);
        Err((o.status.code().unwrap_or(-1), err.lines().filter(|l| !l.starts_with("Warning: Permanently added")).last().unwrap_or("").trim().to_string()))
    }
}

// ---------- «Arreglar» (cero terminal): permisos que faltan en otro equipo ----------
// Lista cerrada: el nombre del arreglo elige un guion fijo; el usuario (validado al vincular) va como $1, nunca dentro del texto.
// La contraseña de sudo de ese equipo llega por la entrada de ssh y no se guarda.
const ARREGLOS: &[(&str, &str, &str)] = &[
    (
        "energia",
        "t=$(mktemp) && printf \"%s ALL=(root) NOPASSWD: /usr/bin/systemctl reboot, /usr/bin/systemctl poweroff\\n\" \"$1\" > \"$t\" && visudo -cqf \"$t\" && install -m 440 -o root -g root \"$t\" /etc/sudoers.d/crewdeck-energia; r=$?; rm -f \"$t\"; exit $r",
        "sudo -n -l /usr/bin/systemctl poweroff >/dev/null",
    ),
    ("docker", "getent group docker >/dev/null || exit 3; usermod -aG docker \"$1\"", "id -nG | tr ' ' '\\n' | grep -qx docker"),
];

fn guion(que: &str) -> Option<(&'static str, &'static str)> {
    ARREGLOS.iter().find(|a| a.0 == que).map(|a| (a.1, a.2))
}

/// Una orden con sudo en otro equipo: `guion` (sin comillas simples) corre como root en `sh -c`, con `args` detrás.
/// Con contraseña, un solo `sudo -S` la lee de la entrada (ssh se la manda ahí; nunca va en argumentos ni registros) y
/// la orden de verdad lo primero que hace es `exec </dev/null`: aunque sudo no la pidiera (NOPASSWD o recordada), lo
/// que quede en la entrada nunca le llega al guion. Así funciona también con `timestamp_timeout=0`, donde el
/// `sudo -S -v && sudo -n` de antes fallaba porque sudo no recuerda nada entre las dos órdenes.
fn con_sudo(con_clave: bool, guion: &str, args: &str) -> String {
    debug_assert!(!guion.contains('\''));
    let sudo = if con_clave { "sudo -S -p ''" } else { "sudo -n" };
    format!("{sudo} sh -c 'exec </dev/null; {guion}' crewdeck{args}")
}

/// La orden remota: el guion entre comillas simples (no lleva ninguna) y el usuario como argumento.
fn orden_arreglo(que: &str, usuario: &str, con_clave: bool) -> Option<String> {
    let (g, _) = guion(que)?;
    if g.contains('\'') || !usuario_valido(usuario) {
        return None;
    }
    // `sudo -K` al final: que sudo no recuerde la contraseña para las órdenes que vengan después en ese equipo.
    Some(format!("{}; r=$?; sudo -K 2>/dev/null; exit $r", con_sudo(con_clave, g, &format!(" {usuario}"))))
}

#[derive(Deserialize)]
pub struct Arreglo {
    que: String,
    #[serde(default)]
    contrasena: String,
}

/// `POST /api/equipos/{id}/arreglar {que: energia|docker, contrasena?}`: da a la cuenta de Crewdeck en ese equipo el permiso
/// que falta (apagar y reiniciar sin contraseña, o usar Docker) y comprueba que ya lo tiene.
pub async fn arreglar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Arreglo>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let q = equipo(&e, id)?;
    if q["via"] == "agente" {
        return Err(error(StatusCode::CONFLICT, "Ese equipo usa el agente de equipo: no hace falta"));
    }
    if guion(&p.que).is_none() {
        return Err(error(StatusCode::NOT_FOUND, "No hay ningún arreglo con ese nombre"));
    }
    if p.contrasena.len() > 1024 || p.contrasena.contains('\n') {
        return Err(error(StatusCode::BAD_REQUEST, "Contraseña no válida"));
    }
    let (host, puerto, usuario) = (q["host"].as_str().unwrap_or(""), q["puerto"].as_u64().unwrap_or(22) as u16, q["usuario"].as_str().unwrap_or(""));
    let orden = orden_arreglo(&p.que, usuario, !p.contrasena.is_empty()).ok_or_else(|| error(StatusCode::BAD_REQUEST, "Usuario no válido"))?;
    let datos = e.0.config.datos.clone();
    let entrada = (!p.contrasena.is_empty()).then_some(p.contrasena.as_str());
    if let Err((c, m)) = ssh(&datos, host, puerto, usuario, &orden, entrada, None).await {
        let l = m.to_lowercase();
        // Textos de sudo y de sudo-rs (Ubuntu 26.04).
        let (cod, txt) = if p.contrasena.is_empty() && (l.contains("password is required") || l.contains("interactive authentication") || l.contains("se necesita una contraseña")) {
            (StatusCode::PRECONDITION_REQUIRED, format!("Escribe la contraseña de «{usuario}» en ese equipo"))
        } else if !p.contrasena.is_empty() && (l.contains("incorrect") || l.contains("try again") || l.contains("authentication") || l.contains("incorrecta")) {
            (StatusCode::FORBIDDEN, format!("Esa no es la contraseña de «{usuario}» en ese equipo"))
        } else if l.contains("sudoers") || l.contains("not allowed") || l.contains("afraid i can't") {
            (StatusCode::FORBIDDEN, format!("«{usuario}» no puede usar sudo en ese equipo: vincúlalo con una cuenta de administrador"))
        } else if c == 3 {
            (StatusCode::CONFLICT, "Ese equipo no tiene Docker".to_string())
        } else {
            (StatusCode::BAD_GATEWAY, format!("No se pudo: {}", explicar(c, &m)))
        };
        return Err(error(cod, &txt));
    }
    let (_, comprobar) = guion(&p.que).unwrap_or_default();
    ssh(&datos, host, puerto, usuario, comprobar, None, None).await.map_err(|_| error(StatusCode::BAD_GATEWAY, "Se hizo el cambio, pero no se nota todavía. Vuelve a intentarlo en un momento"))?;
    let que = if p.que == "energia" { "apagar y reiniciar sin contraseña" } else { "usar Docker" };
    crate::bitacora::anotar(&e, "equipo", &format!("{} dio permiso a «{usuario}» para {que} en {}", yo.usuario, q["nombre"].as_str().unwrap_or("")), json!({ "equipo": id }));
    Ok(Json(json!({ "ok": true })))
}

// ---------- Instalar el agente de equipo por SSH (cero terminal) ----------

#[derive(Deserialize)]
pub struct InstalarAgente {
    host: String,
    #[serde(default = "veintidos")]
    puerto: u16,
    usuario: String,
    /// La de esa cuenta en ese equipo: para entrar por SSH (si no está la llave) y para sudo. No se guarda.
    #[serde(default)]
    contrasena: String,
    #[serde(default)]
    nombre: String,
    /// Equipo por SSH al que el agente se une como ayudante (§5.35): su cuenta no puede usar sudo y esta es otra que sí.
    #[serde(default)]
    equipo: Option<i64>,
    /// La de la persona en Crewdeck (solo con `equipo`: deja un servicio de root en un equipo que ya está aquí).
    #[serde(default)]
    mi_contrasena: String,
    /// El de su app de autenticación, si la cuenta tiene segundo factor.
    #[serde(default)]
    codigo: String,
}

/// Lo que dice la orden remota si el instalador que bajó no es el que calculó este Crewdeck.
const NO_COINCIDE: &str = "El instalador no coincide";

/// La orden remota: baja el instalador de este Crewdeck, comprueba que su sha256 es el que calculó el núcleo (la bajada
/// va por HTTP: alguien en medio podría cambiarlo) y solo entonces lo corre con sudo. Dirección, código y suma validados.
fn orden_instalar_agente(crewdeck: &str, codigo: &str, suma: &str, con_clave: bool) -> Option<String> {
    if !crate::equipo_agente::host_valido(crewdeck) || codigo.is_empty() || !codigo.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    if suma.len() != 64 || !suma.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let crewdeck = crate::equipo_agente::host_canonico(crewdeck);
    Some(format!(
        "command -v curl >/dev/null || {{ echo 'Falta curl en ese equipo' >&2; exit 4; }}; command -v sha256sum >/dev/null || {{ echo 'Falta sha256sum en ese equipo' >&2; exit 4; }}; \
         t=$(mktemp) && curl -fsSL http://{crewdeck}/api/equipo-agente/instalar.sh -o \"$t\" || {{ rm -f \"$t\"; echo 'No se pudo bajar el instalador de Crewdeck' >&2; exit 4; }}; \
         echo \"{suma}  $t\" | sha256sum -c - >/dev/null 2>&1 || {{ rm -f \"$t\"; echo '{NO_COINCIDE}' >&2; exit 4; }}; \
         {} >&2; r=$?; rm -f \"$t\"; sudo -K 2>/dev/null; exit $r",
        con_sudo(con_clave, "exec sh \"$1\" \"$2\"", &format!(" \"$t\" {codigo}"))
    ))
}

/// `POST /api/equipos/agente/instalar`: Crewdeck entra por SSH a otra computadora e instala allí su agente de equipo,
/// que se vincula solo con un código de un solo uso. La contraseña no se guarda.
pub async fn instalar_agente(State(e): State<Estado>, axum::extract::ConnectInfo(dir): axum::extract::ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Json(p): Json<InstalarAgente>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    if p.equipo.is_some() {
        crate::api::exigir_reautenticacion(&e, dir.ip(), &yo, &p.mi_contrasena, &p.codigo)?;
    }
    let (mut host, usuario) = (p.host.trim().to_string(), p.usuario.trim().to_string());
    let mut puerto = p.puerto;
    if let Some(id) = p.equipo {
        // La dirección es la del equipo que ya está en Crewdeck: no se puede usar para unir otro.
        let q = equipo(&e, id)?;
        if q["via"] != "ssh" || q["local"] == true {
            return Err(error(StatusCode::BAD_REQUEST, "Solo para equipos vinculados por SSH"));
        }
        host = q["host"].as_str().unwrap_or("").to_string();
        puerto = q["puerto"].as_u64().unwrap_or(22) as u16;
    }
    if !host_valido(&host) || !usuario_valido(&usuario) || puerto == 0 {
        return Err(error(StatusCode::BAD_REQUEST, "Revisa la dirección y el usuario (minúsculas, números, - y _)"));
    }
    if p.contrasena.len() > 1024 || p.contrasena.contains('\n') {
        return Err(error(StatusCode::BAD_REQUEST, "Contraseña no válida"));
    }
    let crewdeck = h.get(axum::http::header::HOST).and_then(|v| v.to_str().ok()).filter(|v| crate::equipo_agente::host_valido(v)).ok_or_else(|| error(StatusCode::BAD_REQUEST, "No sé con qué dirección me ve ese equipo"))?.to_string();
    let suma = crate::equipo_agente::suma_instalar(&crewdeck).await.ok_or_else(|| error(StatusCode::INTERNAL_SERVER_ERROR, "No encuentro el binario de Crewdeck para el instalador"))?;
    let codigo = match p.equipo {
        Some(id) => crate::equipo_agente::nuevo_codigo_para(id, p.nombre.trim()),
        None => crate::equipo_agente::nuevo_codigo(p.nombre.trim()),
    };
    let hay = !p.contrasena.is_empty();
    let orden = orden_instalar_agente(&crewdeck, &codigo, &suma, hay).ok_or_else(|| error(StatusCode::BAD_REQUEST, "Dirección no válida"))?;
    let datos = e.0.config.datos.clone();
    let pw = hay.then_some(p.contrasena.as_str());
    let antes: Vec<i64> = todos(&e).into_iter().map(|x| x.0).collect();
    // Primero con la llave de Crewdeck (muchos equipos solo aceptan llaves); si no entra, con la contraseña.
    let mut r = ssh_t(&datos, &host, puerto, &usuario, &orden, pw, None, 300, true).await;
    if hay && matches!(&r, Err((_, m)) if m.to_lowercase().contains("permission denied")) {
        r = ssh_t(&datos, &host, puerto, &usuario, &orden, pw, pw, 300, true).await;
    }
    crate::equipo_agente::olvidar_codigo(&codigo);
    if let Err((c, m)) = r {
        let l = m.to_lowercase();
        let txt = if m.contains(NO_COINCIDE) || m.contains("no coincide con el de Crewdeck") {
            "El instalador que bajó ese equipo no es el que manda Crewdeck (¿algo en medio de la red lo cambió?): no se ejecutó nada".to_string()
        } else if l.contains("permission denied") && l.contains("(publickey)") && !l.contains("password") {
            "Ese equipo no acepta contraseñas por SSH: vincúlalo antes por SSH con la llave de Crewdeck".to_string()
        } else if l.contains("permission denied") {
            if hay { "Usuario o contraseña incorrectos".to_string() } else { "Escribe la contraseña de esa cuenta".to_string() }
        } else if !hay && (l.contains("password is required") || l.contains("interactive authentication")) {
            format!("Escribe la contraseña de «{usuario}»: hace falta para sudo")
        } else if hay && (l.contains("incorrect") || l.contains("try again") || l.contains("authentication")) {
            format!("Esa no es la contraseña de «{usuario}» para sudo")
        } else if l.contains("sudoers") || l.contains("not allowed") || l.contains("afraid i can't") {
            format!("«{usuario}» no puede usar sudo en ese equipo: usa una cuenta de administrador")
        } else {
            format!("No se pudo instalar: {}", explicar(c, &m))
        };
        return Err(error(StatusCode::BAD_GATEWAY, &txt));
    }
    let nuevo = match p.equipo {
        Some(id) => todos(&e).into_iter().find(|x| x.0 == id),
        None => todos(&e).into_iter().find(|x| !antes.contains(&x.0)),
    };
    let nombre = nuevo.as_ref().map(|x| x.1.clone()).unwrap_or_else(|| host.clone());
    crate::bitacora::anotar(&e, "equipo", &format!("{} instaló el agente de equipo en {nombre} ({host})", yo.usuario), json!({ "equipo": nuevo.as_ref().map(|x| x.0) }));
    Ok(Json(json!({ "ok": true, "id": nuevo.map(|x| x.0), "nombre": nombre })))
}

#[derive(Deserialize)]
pub struct DesinstalarAgente {
    usuario: String,
    #[serde(default = "veintidos")]
    puerto: u16,
    #[serde(default)]
    contrasena: String,
}

/// `POST /api/equipos/{id}/agente/desinstalar`: entra por SSH (llave o contraseña, que no se guarda), desinstala el agente
/// de ese equipo y lo quita de la lista.
pub async fn desinstalar_agente(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<DesinstalarAgente>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let q = equipo(&e, id)?;
    if q["via"] != "agente" || q["este_telefono"] == true {
        return Err(error(StatusCode::CONFLICT, "Ese equipo no tiene el agente de equipo"));
    }
    let (host, usuario) = (q["host"].as_str().unwrap_or("").to_string(), p.usuario.trim().to_string());
    if !host_valido(&host) || !usuario_valido(&usuario) || p.puerto == 0 {
        return Err(error(StatusCode::BAD_REQUEST, "Revisa el usuario (minúsculas, números, - y _)"));
    }
    if p.contrasena.len() > 1024 || p.contrasena.contains('\n') {
        return Err(error(StatusCode::BAD_REQUEST, "Contraseña no válida"));
    }
    let hay = !p.contrasena.is_empty();
    let orden = format!("{} >&2; r=$?; sudo -K 2>/dev/null; exit $r", con_sudo(hay, "exec /usr/local/bin/crewdeck-equipo equipo desinstalar", ""));
    let datos = e.0.config.datos.clone();
    let pw = hay.then_some(p.contrasena.as_str());
    let mut r = ssh_t(&datos, &host, p.puerto, &usuario, &orden, pw, None, 60, true).await;
    if hay && matches!(&r, Err((_, m)) if m.to_lowercase().contains("permission denied")) {
        r = ssh_t(&datos, &host, p.puerto, &usuario, &orden, pw, pw, 60, true).await;
    }
    if let Err((c, m)) = r {
        let l = m.to_lowercase();
        let txt = if l.contains("permission denied") {
            if hay { "Usuario o contraseña incorrectos".to_string() } else { "Escribe la contraseña de esa cuenta".to_string() }
        } else if !hay && (l.contains("password is required") || l.contains("interactive authentication")) {
            format!("Escribe la contraseña de «{usuario}»: hace falta para sudo")
        } else if hay && (l.contains("incorrect") || l.contains("try again") || l.contains("authentication")) {
            format!("Esa no es la contraseña de «{usuario}» para sudo")
        } else if l.contains("sudoers") || l.contains("not allowed") || l.contains("afraid i can't") {
            format!("«{usuario}» no puede usar sudo en ese equipo: usa una cuenta de administrador")
        } else {
            format!("No se pudo desinstalar: {}", explicar(c, &m))
        };
        return Err(error(StatusCode::BAD_GATEWAY, &txt));
    }
    crate::equipo_agente::olvidar(id);
    let _ = e.0.datos.c().execute("DELETE FROM equipos WHERE id=?1", [id]);
    crate::monitoreo::olvidar(&e, id);
    crate::bitacora::anotar(&e, "equipo", &format!("{} desinstaló el agente de equipo de {}", yo.usuario, q["nombre"].as_str().unwrap_or("?")), Value::Null);
    Ok(Json(json!({ "ok": true })))
}

/// Como `ejecutar`, pasando `entrada` por la entrada estándar (para escribir un archivo con `cat > …`).
pub(crate) async fn ejecutar_con_entrada(e: &Estado, id: i64, comando: &str, entrada: &str, segundos: u64) -> Result<String, (i32, String)> {
    if crate::equipo_agente::es_agente(e, id) {
        return Err((-1, "Ese equipo usa el agente de equipo: no admite comandos SSH".into()));
    }
    let q = equipo(e, id).map_err(|_| (-1, "Ese equipo ya no existe".to_string()))?;
    let (host, puerto, usuario) = (q["host"].as_str().unwrap_or(""), q["puerto"].as_u64().unwrap_or(22) as u16, q["usuario"].as_str().unwrap_or(""));
    ssh_t(&e.0.config.datos, host, puerto, usuario, comando, Some(entrada), None, segundos, false).await
}

/// Ejecuta un comando en un equipo vinculado (para las peticiones de los agentes): (código de salida, salida y errores juntos).
/// Usa solo la llave de Crewdeck y la huella ya conocida.
pub(crate) async fn ejecutar(e: &Estado, id: i64, comando: &str, segundos: u64) -> (i32, String) {
    if crate::equipo_agente::es_agente(e, id) {
        return (-1, "Ese equipo usa el agente de equipo: no admite comandos SSH (solo contenedores y energía)".into());
    }
    let Ok(q) = equipo(e, id) else { return (-1, "Ese equipo ya no existe".into()) };
    let (host, puerto, usuario) = (q["host"].as_str().unwrap_or(""), q["puerto"].as_u64().unwrap_or(22) as u16, q["usuario"].as_str().unwrap_or(""));
    let datos = &e.0.config.datos;
    let mut c = tokio::process::Command::new("ssh");
    c.args(opciones(datos, puerto, false)).args(["-o", "BatchMode=yes"]).arg(format!("{usuario}@{host}")).arg("--").arg(comando);
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let h = match c.spawn() {
        Ok(h) => h,
        Err(_) => return (-1, "Falta ssh (paquete openssh-client)".into()),
    };
    match tokio::time::timeout(Duration::from_secs(segundos), h.wait_with_output()).await {
        Err(_) => (-1, format!("El comando tardó más de {segundos} s y se cortó")),
        Ok(Err(x)) => (-1, x.to_string()),
        Ok(Ok(o)) => {
            let mut t = String::from_utf8_lossy(&o.stdout).to_string();
            let err: String = String::from_utf8_lossy(&o.stderr).lines().filter(|l| !l.starts_with("Warning: Permanently added")).collect::<Vec<_>>().join("\n");
            if !err.trim().is_empty() {
                if !t.is_empty() && !t.ends_with('\n') {
                    t.push('\n');
                }
                t.push_str(&err);
            }
            let codigo = o.status.code().unwrap_or(-1);
            // 255 = el propio ssh falló (no llegó al equipo): explicarlo.
            if codigo == 255 {
                // Ya vinculado: si rechaza la llave, no es lo de «vincula sin contraseña».
                t = if t.contains("Permission denied") { "El equipo rechazó la llave de Crewdeck (¿la quitaron de ~/.ssh/authorized_keys?)".into() } else { explicar(codigo, &t) };
            }
            (codigo, t)
        }
    }
}

/// Todos los equipos vinculados: (id, nombre, es este mismo servidor).
pub(crate) fn todos(e: &Estado) -> Vec<(i64, String, bool)> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare("SELECT id,nombre,local OR este_telefono FROM equipos ORDER BY nombre") else { return vec![] };
    let v = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? == 1))).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
    v
}

/// (id, nombre) de un equipo por su nombre (sin distinguir mayúsculas).
pub(crate) fn por_nombre(e: &Estado, nombre: &str) -> Option<(i64, String)> {
    e.0.datos.c().query_row("SELECT id,nombre FROM equipos WHERE nombre=?1 COLLATE NOCASE", [nombre], |r| Ok((r.get(0)?, r.get(1)?))).ok()
}

fn explicar(codigo: i32, m: &str) -> String {
    match codigo {
        5 => "Usuario o contraseña incorrectos".into(),
        6 => "La huella del equipo no coincide con la que Crewdeck conocía".into(),
        _ if m.contains("Connection refused") => "El equipo no acepta conexiones SSH en ese puerto (¿está instalado openssh-server?)".into(),
        _ if m.contains("No route") || m.contains("timed out") || m.contains("Could not resolve") => "No se pudo llegar al equipo: revisa la dirección".into(),
        _ if m.contains("Host key verification failed") || m.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") => "La huella del equipo cambió: si lo reinstalaste, quítalo y vuelve a vincularlo".into(),
        _ if m.contains("Permission denied (publickey)") => "Ese equipo no acepta contraseñas por SSH, solo llaves: añade a mano la llave de Crewdeck (botón «Copiar llave») y vincula sin contraseña".into(),
        _ if m.contains("Permission denied") => "El equipo rechazó la llave de Crewdeck".into(),
        _ => format!("SSH falló: {m}"),
    }
}

fn fila(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, i64>(0)?, "nombre": r.get::<_, String>(1)?, "host": r.get::<_, String>(2)?, "puerto": r.get::<_, i64>(3)?,
        "usuario": r.get::<_, String>(4)?, "local": r.get::<_, i64>(5)? == 1, "huella": r.get::<_, Option<String>>(6)?, "creado": r.get::<_, i64>(7)?, "mac": r.get::<_, Option<String>>(8)?, "via": r.get::<_, String>(9)?, "version": r.get::<_, Option<String>>(10)?, "monitor": r.get::<_, i64>(11)? == 1, "este_telefono": r.get::<_, i64>(12)? == 1,
    }))
}
const COLS: &str = "id,nombre,host,puerto,usuario,local,huella,creado,mac,via,version,monitor,este_telefono";

fn equipo(e: &Estado, id: i64) -> R<Value> {
    e.0.datos.c().query_row(&format!("SELECT {COLS} FROM equipos WHERE id=?1"), [id], fila).map_err(|_| error(StatusCode::NOT_FOUND, "Ese equipo no existe"))
}

/// ¿Este servidor acepta SSH? (para el asistente: si no, explicar cómo instalar openssh-server).
async fn ssh_local() -> bool {
    tokio::time::timeout(Duration::from_secs(2), tokio::net::TcpStream::connect("127.0.0.1:22")).await.is_ok_and(|r| r.is_ok())
}

/// La llave pública de Crewdeck (la crea si hace falta), para añadirla a mano en equipos que no aceptan contraseña.
pub async fn llave_publica(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let p = preparar_llave(&e.0.config.datos).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    Ok(Json(json!({ "llave_publica": p, "orden": format!("mkdir -p ~/.ssh && chmod 700 ~/.ssh && echo '{p}' >> ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys") })))
}

pub async fn lista(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let l: Vec<Value> = {
        let c = e.0.datos.c();
        let mut q = c.prepare(&format!("SELECT {COLS} FROM equipos ORDER BY local DESC, nombre")).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "Error de la base de datos"))?;
        let v = q.query_map([], fila).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
        v
    };
    let publica = std::fs::read_to_string(llave(&e.0.config.datos).with_extension("pub")).ok().map(|s| s.trim().to_string());
    Ok(Json(json!({
        "equipos": l,
        "llave_publica": publica,
        "este_servidor": { "nombre": crate::sistema::nombre_equipo(), "ssh": ssh_local().await, "vinculado": l.iter().any(|x| x["local"] == true) },
    })))
}

#[derive(Deserialize)]
pub struct Vincular {
    #[serde(default)]
    nombre: String,
    #[serde(default)]
    host: String,
    #[serde(default = "veintidos")]
    puerto: u16,
    usuario: String,
    /// Vacía = la llave ya se añadió a mano (equipos que no aceptan contraseña por SSH): solo se comprueba.
    #[serde(default)]
    contrasena: String,
    /// Este mismo servidor (para su terminal).
    #[serde(default)]
    local: bool,
}
fn veintidos() -> u16 {
    22
}

/// Vincula un equipo: con la contraseña (una sola vez) instala la llave de Crewdeck y comprueba que entra con ella.
pub async fn vincular(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Vincular>) -> R<(StatusCode, Json<Value>)> {
    admin(&e, &h)?;
    let datos = e.0.config.datos.clone();
    let host = if p.local { "127.0.0.1".to_string() } else { p.host.trim().to_string() };
    let nombre = if p.local && p.nombre.trim().is_empty() { crate::sistema::nombre_equipo() } else { p.nombre.trim().to_string() };
    let usuario = p.usuario.trim().to_string();
    if !host_valido(&host) || !usuario_valido(&usuario) || p.puerto == 0 || !(1..=60).contains(&nombre.chars().count()) {
        return Err(error(StatusCode::BAD_REQUEST, "Revisa el nombre (1 a 60), la dirección y el usuario (minúsculas, números, - y _)"));
    }
    if p.contrasena.len() > 1024 {
        return Err(error(StatusCode::BAD_REQUEST, "Contraseña demasiado larga"));
    }
    if p.local && e.0.datos.c().query_row("SELECT 1 FROM equipos WHERE local=1", [], |_| Ok(())).is_ok() {
        return Err(error(StatusCode::CONFLICT, "Este servidor ya está vinculado: quítalo primero para cambiar el usuario"));
    }
    if p.local && !ssh_local().await {
        return Err(error(StatusCode::CONFLICT, "Este servidor no acepta SSH: instala openssh-server (sudo apt install openssh-server) y vuelve a intentarlo"));
    }
    let publica = preparar_llave(&datos).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    // La llave llega por la entrada estándar: así no hay que escaparla dentro de la orden.
    let instalar = "umask 077; mkdir -p ~/.ssh && touch ~/.ssh/authorized_keys && read -r K && { grep -qxF \"$K\" ~/.ssh/authorized_keys || printf '%s\\n' \"$K\" >> ~/.ssh/authorized_keys; }";
    if p.contrasena.is_empty() {
        // Sin contraseña: la llave se añadió a mano. Primera conexión: se acepta y se guarda la huella del equipo.
        let mut o = vec!["-F".to_string(), "/dev/null".into()];
        o.extend(opciones(&datos, p.puerto, true).into_iter().skip(2));
        let r = tokio::process::Command::new("ssh").args(&o).args(["-o", "BatchMode=yes", &format!("{usuario}@{host}"), "--", "true"]).output().await;
        if !r.as_ref().is_ok_and(|x| x.status.success()) {
            let m = r.map(|x| String::from_utf8_lossy(&x.stderr).to_string()).unwrap_or_default();
            let ultima = m.lines().last().unwrap_or("");
            // Sin contraseña, «solo llaves» significa que la llave aún no está: decirlo así, en una frase.
            let texto = if ultima.contains("Permission denied") {
                format!("Ese equipo todavía no tiene la llave de Crewdeck: añádela a ~/.ssh/authorized_keys de «{usuario}» y vuelve a intentarlo.")
            } else {
                format!("{}. Si el equipo responde, añade la llave de Crewdeck a ~/.ssh/authorized_keys de «{usuario}».", explicar(255, ultima).trim_end_matches('.'))
            };
            return Err(error(StatusCode::BAD_GATEWAY, &texto));
        }
    } else {
        ssh(&datos, &host, p.puerto, &usuario, instalar, Some(&publica), Some(&p.contrasena)).await.map_err(|(c, m)| {
            // Con contraseña, «Permission denied (publickey,password)» es contraseña mala; «(publickey)» a secas, que no acepta contraseñas.
            let txt = if m.contains("Permission denied") && !m.contains("(publickey)") { "Usuario o contraseña incorrectos".to_string() } else { explicar(c, &m) };
            error(StatusCode::BAD_GATEWAY, &txt)
        })?;
    }
    // Comprobación: ya sin contraseña.
    let quien = ssh(&datos, &host, p.puerto, &usuario, "id -un", None, None).await.map_err(|(c, m)| error(StatusCode::BAD_GATEWAY, &format!("Se instaló la llave pero no se pudo entrar con ella: {}", explicar(c, &m))))?;
    let huella = huella(&datos, &host, p.puerto).await;
    let r = e.0.datos.c().execute(
        "INSERT INTO equipos(nombre,host,puerto,usuario,local,huella,creado) VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![nombre, host, p.puerto, usuario, p.local as i64, huella, crate::datos::ahora()],
    );
    if r.is_err() {
        return Err(error(StatusCode::CONFLICT, &format!("Ya hay un equipo llamado «{nombre}»")));
    }
    let id = e.0.datos.c().last_insert_rowid();
    crate::bitacora::anotar(&e, "equipo", &format!("Equipo nuevo: {nombre} ({usuario}@{host})"), json!({ "equipo": id }));
    let mut v = equipo(&e, id)?;
    v["entra_como"] = json!(quien.trim());
    Ok((StatusCode::CREATED, Json(v)))
}

async fn huella(datos: &Ruta, host: &str, puerto: u16) -> Option<String> {
    let nombre = if puerto == 22 { host.to_string() } else { format!("[{host}]:{puerto}") };
    let o = tokio::process::Command::new("ssh-keygen").args(["-l", "-F", &nombre, "-f"]).arg(conocidos(datos)).output().await.ok()?;
    String::from_utf8_lossy(&o.stdout).lines().find(|l| !l.starts_with('#')).and_then(|l| l.split_whitespace().find(|x| x.starts_with("SHA256:")).map(String::from))
}

pub async fn probar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let q = equipo(&e, id)?;
    if q["via"] == "agente" {
        return Ok(Json(match crate::equipo_agente::ultimo(id) {
            Ok(r) => json!({ "ok": true, "ms": 0, "salida": format!("Agente de equipo {}, último contacto hace {} s", r.version, crate::datos::ahora() - r.momento) }),
            Err(m) => json!({ "ok": false, "mensaje": m }),
        }));
    }
    let inicio = std::time::Instant::now();
    let r = ssh(&e.0.config.datos, q["host"].as_str().unwrap_or(""), q["puerto"].as_u64().unwrap_or(22) as u16, q["usuario"].as_str().unwrap_or(""), "id -un; uname -sr", None, None).await;
    Ok(Json(match r {
        Ok(s) => json!({ "ok": true, "ms": inicio.elapsed().as_millis() as u64, "salida": s.trim() }),
        Err((c, m)) => json!({ "ok": false, "mensaje": explicar(c, &m) }),
    }))
}

/// Quita el equipo: borra la llave de Crewdeck de ese usuario (si llega) y olvida su huella.
pub async fn quitar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let q = equipo(&e, id)?;
    if q["este_telefono"] == true && crate::plataforma::es_android() {
        return Err(error(StatusCode::CONFLICT, "Crewdeck corre en este teléfono: no se puede quitar de la lista"));
    }
    crate::bitacora::anotar(&e, "equipo", &format!("{} quitó el equipo {}", yo.usuario, q["nombre"].as_str().unwrap_or("?")), Value::Null);
    let datos = e.0.config.datos.clone();
    let (host, puerto, usuario) = (q["host"].as_str().unwrap_or("").to_string(), q["puerto"].as_u64().unwrap_or(22) as u16, q["usuario"].as_str().unwrap_or("").to_string());
    let mut aviso = None;
    // Otro equipo vinculado es la misma máquina (misma huella) con el mismo usuario: la llave le sigue haciendo falta.
    let huella = q["huella"].as_str().unwrap_or("").to_string();
    let compartida: i64 = if huella.is_empty() { 0 } else {
        e.0.datos.c().query_row("SELECT COUNT(*) FROM equipos WHERE huella=?1 AND usuario=?2 AND id<>?3", params![huella, usuario, id], |r| r.get(0)).unwrap_or(0)
    };
    if q["via"] == "agente" {
        // Sin llave SSH: al borrar su token, el agente deja de ser aceptado (y lo dice en su registro).
        crate::equipo_agente::olvidar(id);
    } else if compartida > 0 {
        // No se toca authorized_keys.
    } else if let Ok(publica) = std::fs::read_to_string(llave(&datos).with_extension("pub")) {
        let borrar = "read -r K && f=~/.ssh/authorized_keys && [ -f \"$f\" ] && grep -vxF \"$K\" \"$f\" > \"$f.crewdeck\"; cat \"$f.crewdeck\" > \"$f\" && rm -f \"$f.crewdeck\"";
        if let Err((c, m)) = ssh(&datos, &host, puerto, &usuario, borrar, Some(publica.trim()), None).await {
            aviso = Some(format!("No se pudo quitar la llave de Crewdeck de ese equipo ({}). Bórrala a mano de ~/.ssh/authorized_keys.", explicar(c, &m)));
        }
    }
    let otros: i64 = e.0.datos.c().query_row("SELECT COUNT(*) FROM equipos WHERE host=?1 AND puerto=?2 AND id<>?3", params![host, puerto, id], |r| r.get(0)).unwrap_or(0);
    if otros == 0 {
        let nombre = if puerto == 22 { host.clone() } else { format!("[{host}]:{puerto}") };
        let _ = tokio::process::Command::new("ssh-keygen").args(["-R", &nombre, "-f"]).arg(conocidos(&datos)).output().await;
    }
    e.0.datos.c().execute("DELETE FROM equipos WHERE id=?1", [id]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "Error de la base de datos"))?;
    crate::monitoreo::olvidar(&e, id);
    Ok(Json(json!({ "ok": true, "aviso": aviso })))
}

/// Terminal de un equipo (o de este servidor) por WebSocket. Mismo protocolo que la del contenedor (PLAN-FASE2, S2b).
pub async fn terminal(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Query(q): Query<crate::terminal::Abrir>, ws: WebSocketUpgrade) -> R<Response> {
    let u = admin(&e, &h)?;
    if !crate::terminal::usar_pase(&q.pase, u.id) {
        return Err(error(StatusCode::FORBIDDEN, "El pase no es válido o caducó: vuelve a confirmar"));
    }
    let x = equipo(&e, id)?;
    if crate::terminal::ABIERTAS.load(Ordering::Relaxed) >= crate::terminal::MAX_TERMINALES {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Ya hay demasiadas terminales abiertas: cierra alguna"));
    }
    eprintln!("{} abre una terminal en {} ({}@{})", u.usuario, x["nombre"].as_str().unwrap_or(""), x["usuario"].as_str().unwrap_or(""), x["host"].as_str().unwrap_or(""));
    let mut prog = vec!["ssh".to_string()];
    prog.extend(opciones(&e.0.config.datos, x["puerto"].as_u64().unwrap_or(22) as u16, false));
    prog.extend(["-o".into(), "BatchMode=yes".into(), "-tt".into(), format!("{}@{}", x["usuario"].as_str().unwrap_or(""), x["host"].as_str().unwrap_or(""))]);
    let (cols, filas) = (q.cols.unwrap_or(100).clamp(10, 500), q.filas.unwrap_or(30).clamp(5, 200));
    Ok(ws.on_upgrade(move |s| async move {
        crate::terminal::ABIERTAS.fetch_add(1, Ordering::Relaxed);
        if let Err(m) = crate::terminal::sesion(s, prog, vec![], cols, filas).await {
            eprintln!("Terminal: {m}");
        }
        crate::terminal::ABIERTAS.fetch_sub(1, Ordering::Relaxed);
    }))

}

// ---------- Instalar Docker en otro equipo (DISENO §5.35, pieza 1) ----------
// El guion es fijo (sin comillas simples: va dentro de `sh -c '…'` con sudo) y no lleva nada de fuera: el usuario al
// que se da el grupo docker es $1 (validado; vacío con el agente de equipo, que corre como root) y la variante es $2
// («distro» o «oficial», validada). Paquetes de la distribución por defecto; el repositorio oficial de Docker solo
// para Debian, Ubuntu y derivadas, con la huella de su clave fijada aquí (decisión del proyecto, 2026-12-24).
// Salidas: 5 = distribución no soportada, 6 = falló la instalación, 7 = la clave de Docker no es la esperada.
pub(crate) const GUION_DOCKER: &str = r#"U="${1:-}"; V="${2:-distro}"
. /etc/os-release 2>/dev/null || { echo "No se reconoce la distribución de ese equipo" >&2; exit 5; }
F=" ${ID:-} ${ID_LIKE:-} "
if ! command -v docker >/dev/null 2>&1; then
 case "$F" in
  *" debian "*|*" ubuntu "*|*" raspbian "*)
   export DEBIAN_FRONTEND=noninteractive
   apt-get update -q >&2 || exit 6
   if [ "$V" = oficial ]; then
    apt-get install -y -q ca-certificates curl gnupg >&2 || exit 6
    case "$F" in *" ubuntu "*) D=ubuntu; C="${UBUNTU_CODENAME:-${VERSION_CODENAME:-}}";; *) D=debian; C="${VERSION_CODENAME:-}";; esac
    [ -n "$C" ] || { echo "No se sabe qué versión de la distribución es" >&2; exit 5; }
    T=$(mktemp -d) || exit 6
    curl -fsSL "https://download.docker.com/linux/$D/gpg" -o "$T/k" || { rm -rf "$T"; echo "No se pudo bajar la clave de Docker" >&2; exit 6; }
    # Una sola llave principal y que sea la de Docker: apt confiaría en cualquier otra que viniera en el mismo archivo.
    N=$(gpg --show-keys --with-colons "$T/k" 2>/dev/null | grep -c "^pub:")
    P=$(gpg --show-keys --with-colons "$T/k" 2>/dev/null | awk -F: "/^fpr:/ {print \$10; exit}")
    [ "$N" = 1 ] && [ "$P" = 9DC858229FC7DD38854AE2D88D81803C0EBFCD88 ] || { rm -rf "$T"; echo "La clave de Docker no es la esperada: no se instala nada" >&2; exit 7; }
    install -d -m 755 /etc/apt/keyrings && install -m 644 "$T/k" /etc/apt/keyrings/docker.asc; rm -rf "$T"
    echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/$D $C stable" > /etc/apt/sources.list.d/docker.list
    apt-get update -q >&2 && apt-get install -y -q docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin >&2 || exit 6
   else
    apt-get install -y -q docker.io >&2 || exit 6
    apt-get install -y -q docker-compose-v2 >&2 || apt-get install -y -q docker-compose-plugin >&2 || apt-get install -y -q docker-compose >&2 || echo "Aviso: no hay docker compose en los paquetes de esa distribución" >&2
   fi;;
  *" fedora "*|*" rhel "*|*" centos "*)
   [ "$V" = oficial ] && { echo "El repositorio oficial de Docker solo se usa en Debian y Ubuntu: elige los paquetes de la distribución" >&2; exit 5; }
   dnf install -y moby-engine docker-compose >&2 || dnf install -y docker docker-compose >&2 || exit 6;;
  *) echo "Distribución no soportada: ${ID:-desconocida} (solo Debian, Ubuntu, Fedora y derivadas)" >&2; exit 5;;
 esac
fi
systemctl enable --now docker >&2 || exit 6
if [ -n "$U" ]; then getent group docker >/dev/null || groupadd docker; usermod -aG docker "$U" || exit 6; fi
docker version --format "{{.Server.Version}}""#;

pub(crate) fn variante_docker_valida(v: &str) -> bool {
    matches!(v, "distro" | "oficial")
}

/// Mensaje para la persona según la salida del guion (por SSH o del agente de equipo).
pub(crate) fn explicar_docker(codigo: i32, m: &str) -> String {
    let ultima = m.trim().lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("").trim();
    match codigo {
        5 | 7 => ultima.to_string(),
        _ if m.contains("Could not get lock") || m.contains("Unable to acquire") => "Ese equipo está instalando otra cosa ahora mismo: vuelve a intentarlo en unos minutos".into(),
        _ if ultima.is_empty() => "No se pudo instalar Docker".into(),
        _ => format!("No se pudo instalar Docker: {}", ultima.chars().take(300).collect::<String>()),
    }
}

/// La orden remota por SSH: el guion con sudo, el usuario y la variante como argumentos.
fn orden_docker(usuario: &str, variante: &str, con_clave: bool) -> Option<String> {
    if GUION_DOCKER.contains('\'') || !usuario_valido(usuario) || !variante_docker_valida(variante) {
        return None;
    }
    Some(format!("{}; r=$?; sudo -K 2>/dev/null; exit $r", con_sudo(con_clave, GUION_DOCKER, &format!(" {usuario} {variante}"))))
}

/// Qué tiene ese equipo: `si` (Docker y permiso), `sin_permiso` (Docker, pero su usuario no está en el grupo) o `no`.
const GUION_ESTADO: &str = r#". /etc/os-release 2>/dev/null; printf "distro=%s %s\n" "${ID:-}" "${ID_LIKE:-}"; if ! command -v docker >/dev/null 2>&1; then echo docker=no; elif v=$(docker version --format "{{.Server.Version}}" 2>/dev/null); then echo "docker=si $v"; else echo docker=sin_permiso; fi; if command -v sudo >/dev/null && sudo -n true 2>/dev/null; then echo sudo=sin_clave; fi; true"#;

fn leer_estado(s: &str) -> Value {
    let campo = |k: &str| s.lines().find_map(|l| l.strip_prefix(k)).map(str::trim).unwrap_or("");
    let d = campo("docker=");
    let (estado, version) = d.split_once(' ').unwrap_or((d, ""));
    let distro = campo("distro=");
    let familia = if distro.split_whitespace().any(|x| matches!(x, "debian" | "ubuntu" | "raspbian")) {
        "debian"
    } else if distro.split_whitespace().any(|x| matches!(x, "fedora" | "rhel" | "centos")) {
        "fedora"
    } else {
        ""
    };
    json!({
        "docker": if matches!(estado, "si" | "sin_permiso" | "no") { estado } else { "desconocido" },
        "version": (!version.is_empty()).then(|| version.chars().take(40).collect::<String>()),
        "distro": distro.split_whitespace().next().unwrap_or("").chars().take(40).collect::<String>(),
        "compatible": !familia.is_empty(),
        "oficial": familia == "debian",
        "sudo_sin_clave": s.lines().any(|l| l.trim() == "sudo=sin_clave"),
    })
}

/// `GET /api/equipos/{id}/docker/estado`: si ese equipo tiene Docker y si Crewdeck puede instalarlo (y cómo).
pub async fn docker_estado(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let q = equipo(&e, id)?;
    if q["local"] == true || q["este_telefono"] == true {
        return Err(error(StatusCode::BAD_REQUEST, "Ese equipo no se maneja desde aquí"));
    }
    let ayudante = crate::equipo_agente::tiene_ayudante(&e, id);
    if q["via"] == "agente" {
        let r = crate::equipo_agente::ultimo(id).map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
        return Ok(Json(json!({ "via": "agente", "docker": if r.docker.is_some() { "si" } else { "no" }, "compatible": true, "oficial": true, "ayudante": true })));
    }
    let (host, puerto, usuario) = (q["host"].as_str().unwrap_or(""), q["puerto"].as_u64().unwrap_or(22) as u16, q["usuario"].as_str().unwrap_or(""));
    let s = ssh(&e.0.config.datos, host, puerto, usuario, GUION_ESTADO, None, None).await.map_err(|(c, m)| error(StatusCode::BAD_GATEWAY, &explicar(c, &m)))?;
    let mut v = leer_estado(&s);
    v["via"] = json!("ssh");
    v["ayudante"] = json!(ayudante);
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct InstalarDocker {
    #[serde(default = "distro")]
    variante: String,
    /// La de la cuenta vinculada en ese equipo, para sudo (no se guarda). Vacía si no la pide.
    #[serde(default)]
    contrasena: String,
    /// La de la persona en Crewdeck: instalar Docker da root en ese equipo a quien use Docker.
    #[serde(default)]
    mi_contrasena: String,
    /// El de su app de autenticación, si la cuenta tiene segundo factor.
    #[serde(default)]
    codigo: String,
}

fn distro() -> String {
    "distro".into()
}

/// `POST /api/equipos/{id}/docker/instalar {variante, contrasena?, mi_contrasena}`: instala Docker en ese equipo y da a
/// su cuenta de Crewdeck el grupo docker. Con el agente de equipo (o su ayudante) va por su lista cerrada de órdenes;
/// si no, por SSH con sudo. Si la cuenta no puede usar sudo, responde 403 con `sin_sudo` para ofrecer el ayudante.
pub async fn docker_instalar(State(e): State<Estado>, axum::extract::ConnectInfo(dir): axum::extract::ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<InstalarDocker>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_reautenticacion(&e, dir.ip(), &yo, &p.mi_contrasena, &p.codigo)?;
    if !variante_docker_valida(&p.variante) {
        return Err(error(StatusCode::BAD_REQUEST, "La variante es «distro» u «oficial»"));
    }
    if p.contrasena.len() > 1024 || p.contrasena.contains('\n') {
        return Err(error(StatusCode::BAD_REQUEST, "Contraseña no válida"));
    }
    let q = equipo(&e, id)?;
    if q["local"] == true || q["este_telefono"] == true {
        return Err(error(StatusCode::BAD_REQUEST, "Ese equipo no se maneja desde aquí"));
    }
    let nombre = q["nombre"].as_str().unwrap_or("").to_string();
    let variante = if p.variante == "oficial" { "el repositorio oficial de Docker" } else { "los paquetes de la distribución" };
    let resultado = if q["via"] == "agente" || crate::equipo_agente::tiene_ayudante(&e, id) {
        // Un agente recién instalado tarda unos segundos en mandar su primera medida.
        for _ in 0..20 {
            if crate::equipo_agente::ultimo(id).is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        // Al ayudante se le dice qué cuenta de este equipo usa Crewdeck por SSH, para darle el grupo docker.
        let objetivo = if q["via"] == "agente" { p.variante.clone() } else { format!("{} {}", p.variante, q["usuario"].as_str().unwrap_or("")) };
        crate::equipo_agente::ordenar(id, "instalar_docker", objetivo.trim(), 1500).await.map_err(|m| {
            if m.contains("orden no permitida") {
                error(StatusCode::CONFLICT, "El agente de equipo de ese equipo es de una versión anterior: actualízalo y vuelve a intentarlo")
            } else {
                error(StatusCode::BAD_GATEWAY, &explicar_docker(1, &m))
            }
        })?
    } else {
        let (host, puerto, usuario) = (q["host"].as_str().unwrap_or(""), q["puerto"].as_u64().unwrap_or(22) as u16, q["usuario"].as_str().unwrap_or(""));
        let orden = orden_docker(usuario, &p.variante, !p.contrasena.is_empty()).ok_or_else(|| error(StatusCode::BAD_REQUEST, "Usuario no válido"))?;
        let entrada = (!p.contrasena.is_empty()).then_some(p.contrasena.as_str());
        match ssh_t(&e.0.config.datos, host, puerto, usuario, &orden, entrada, None, 1500, false).await {
            Ok(s) => s,
            Err((c, m)) => {
                let l = m.to_lowercase();
                let r = if p.contrasena.is_empty() && (l.contains("password is required") || l.contains("interactive authentication") || l.contains("se necesita una contraseña")) {
                    error(StatusCode::PRECONDITION_REQUIRED, &format!("Escribe la contraseña de «{usuario}» en ese equipo"))
                } else if !p.contrasena.is_empty() && (l.contains("incorrect") || l.contains("try again") || l.contains("incorrecta") || l.contains("authentication")) {
                    // sudo-rs (Ubuntu 26.04) con una contraseña mala: «Authentication required but not attempted».
                    error(StatusCode::FORBIDDEN, &format!("Esa no es la contraseña de «{usuario}» en ese equipo"))
                } else if l.contains("sudoers") || l.contains("not allowed") || l.contains("afraid i can't") || l.contains("no está en el archivo") {
                    // Sin sudo no se puede desde aquí: la web ofrece instalar el agente de equipo (respuesta del proyecto).
                    return Err(crate::api::Error(StatusCode::FORBIDDEN, format!("«{usuario}» no puede usar sudo en ese equipo"), Some(json!({ "sin_sudo": true }))));
                } else {
                    error(StatusCode::BAD_GATEWAY, &if (5..=7).contains(&c) { explicar_docker(c, &m) } else if c == 255 { explicar(c, &m) } else { explicar_docker(c, &m) })
                };
                crate::bitacora::anotar(&e, "equipo", &format!("{} intentó instalar Docker en {nombre} ({variante}) y falló", yo.usuario), json!({ "equipo": id }));
                return Err(r);
            }
        }
    };
    let version: String = resultado.lines().last().unwrap_or("").trim().chars().filter(|c| c.is_ascii_alphanumeric() || ".-+~".contains(*c)).take(40).collect();
    crate::bitacora::anotar(&e, "equipo", &format!("{} instaló Docker {version} en {nombre} ({variante})", yo.usuario), json!({ "equipo": id }));
    Ok(Json(json!({ "ok": true, "version": version })))
}

#[derive(Deserialize)]
pub struct PedirAyudante {
    #[serde(default)]
    mi_contrasena: String,
    /// El de su app de autenticación, si la cuenta tiene segundo factor.
    #[serde(default)]
    codigo: String,
}

/// `POST /api/equipos/{id}/ayudante`: para un equipo por SSH cuya cuenta no puede usar sudo. Da la orden (con un código
/// de un solo uso ligado a ese equipo) para instalar allí el agente de equipo con una cuenta que sí pueda; al
/// vincularse, el equipo sigue siendo el mismo (SSH) y el agente solo cumple su lista cerrada de órdenes.
pub async fn ayudante(State(e): State<Estado>, axum::extract::ConnectInfo(dir): axum::extract::ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<PedirAyudante>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_reautenticacion(&e, dir.ip(), &yo, &p.mi_contrasena, &p.codigo)?;
    let q = equipo(&e, id)?;
    if q["via"] != "ssh" || q["local"] == true {
        return Err(error(StatusCode::BAD_REQUEST, "Solo para equipos vinculados por SSH"));
    }
    let host = h.get(axum::http::header::HOST).and_then(|v| v.to_str().ok()).filter(|v| crate::equipo_agente::host_valido(v)).ok_or_else(|| error(StatusCode::BAD_REQUEST, "No sé con qué dirección me ve ese equipo"))?;
    let codigo = crate::equipo_agente::nuevo_codigo_para(id, q["nombre"].as_str().unwrap_or(""));
    crate::bitacora::anotar(&e, "equipo", &format!("{} pidió la orden para instalar el agente de equipo en {}", yo.usuario, q["nombre"].as_str().unwrap_or("")), json!({ "equipo": id }));
    Ok(Json(json!({ "codigo": codigo, "orden": crate::equipo_agente::orden_instalar(host, &codigo), "caduca_en": crate::equipo_agente::CADUCA_CODIGO.as_secs() })))
}

#[cfg(test)]
mod pruebas_arreglos {
    use super::*;

    #[test]
    fn arreglos_cerrados() {
        // Con contraseña: un solo `sudo -S` (vale con timestamp_timeout=0) y lo primero de la orden es cerrar la entrada.
        let o = orden_arreglo("energia", "ana", true).expect("energia");
        assert!(o.starts_with("sudo -S -p '' sh -c 'exec </dev/null; t=$(mktemp)") && o.contains("' crewdeck ana; r=$?; sudo -K") && o.matches('\'').count() == 4);
        assert!(!o.contains(" -v ") && !o.contains("sudo -n"));
        assert!(orden_arreglo("docker", "ana", false).expect("docker").starts_with("sudo -n sh -c 'exec </dev/null; getent"));
        let suma = "a".repeat(64);
        let o = orden_instalar_agente("192.168.0.20:8080", "AB23CD45", &suma, true).expect("instalar");
        assert!(o.contains("http://192.168.0.20:8080/api/equipo-agente/instalar.sh") && o.contains("sudo -S -p '' sh -c 'exec </dev/null; exec sh \"$1\" \"$2\"' crewdeck \"$t\" AB23CD45 >&2;") && o.contains("sudo -K"));
        // La suma se comprueba antes de cualquier sudo, y si no coincide se sale sin correr nada.
        let (comprobar, correr) = (o.find(&format!("echo \"{suma}  $t\" | sha256sum -c -")).expect("comprueba"), o.find("sudo -S").expect("sudo"));
        assert!(comprobar < correr && o.contains(&format!("echo '{NO_COINCIDE}' >&2; exit 4; }}")));
        assert!(orden_instalar_agente("192.168.0.20:8080", "AB23CD45", &suma, false).expect("sin clave").contains("; sudo -n sh -c 'exec </dev/null; exec sh \"$1\" \"$2\"' crewdeck \"$t\" AB23CD45 >&2;"));
        // Puerto 80: curl no lo manda en Host, así que el instalador (y su suma) van sin él.
        assert!(orden_instalar_agente("casa:80", "A1", &suma, false).expect("80").contains("http://casa/api/"));
        for mala in ["", "abc", &"g".repeat(64), &format!("{suma}; reboot")] {
            assert!(orden_instalar_agente("h:8080", "A1", mala, false).is_none(), "{mala}");
        }
        assert!(orden_instalar_agente("x;reboot", "1", &suma, true).is_none() && orden_instalar_agente("h:80", "A B", &suma, false).is_none());
        assert!(orden_arreglo("otro", "ana", true).is_none() && orden_arreglo("docker", "ana; reboot", true).is_none());
        for (_, g, _) in ARREGLOS {
            assert!(!g.contains('\''));
        }
    }

    #[test]
    fn instalar_docker() {
        // Lista cerrada de variantes y usuario validado: nada de fuera entra en el texto del guion.
        assert!(variante_docker_valida("distro") && variante_docker_valida("oficial"));
        assert!(!variante_docker_valida("") && !variante_docker_valida("distro;id") && !variante_docker_valida("Oficial"));
        assert!(!GUION_DOCKER.contains('\''), "va entre comillas simples");
        assert!(!GUION_DOCKER.contains("get.docker.com") && GUION_DOCKER.contains("9DC858229FC7DD38854AE2D88D81803C0EBFCD88"));
        let o = orden_docker("ana", "oficial", true).expect("orden");
        assert!(o.starts_with("sudo -S -p '' sh -c 'exec </dev/null; U=") && o.contains("' crewdeck ana oficial; r=$?; sudo -K"));
        assert_eq!(o.matches('\'').count(), 4);
        assert!(orden_docker("ana;id", "distro", false).is_none() && orden_docker("ana", "x", false).is_none());
        assert!(orden_docker("ana", "distro", false).expect("sin clave").starts_with("sudo -n sh -c"));
        let v = leer_estado("distro=ubuntu debian\ndocker=si 27.5.1\nsudo=sin_clave\n");
        assert_eq!(v["docker"], "si");
        assert_eq!(v["version"], "27.5.1");
        assert_eq!(v["oficial"], true);
        assert_eq!(v["sudo_sin_clave"], true);
        let v = leer_estado("distro=fedora \ndocker=no\n");
        assert_eq!((v["docker"].as_str(), v["compatible"].as_bool(), v["oficial"].as_bool()), (Some("no"), Some(true), Some(false)));
        let v = leer_estado("distro=arch \ndocker=raro\n");
        assert_eq!((v["docker"].as_str(), v["compatible"].as_bool()), (Some("desconocido"), Some(false)));
        assert_eq!(explicar_docker(7, "x\nLa clave de Docker no es la esperada: no se instala nada\n"), "La clave de Docker no es la esperada: no se instala nada");
        assert!(explicar_docker(100, "E: Could not get lock /var/lib/dpkg/lock-frontend").contains("otra cosa"));
    }
}
