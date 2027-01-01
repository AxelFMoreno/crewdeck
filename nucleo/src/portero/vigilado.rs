//! Docker vigilado (2026-12-31): un socket de Docker **por proyecto** para las apps que dirigen otros contenedores
//! (un servidor de compilación que enciende su VM, crea sus constructores y lanza compilaciones de usar y tirar…).
//!
//! El socket de Docker de verdad nunca se monta (equivale a root). En su lugar, un administrador activa el Docker
//! vigilado de un proyecto con su contraseña y el **código del portero**; el ayudante abre entonces
//! `/run/crewdeck-docker/<proyecto>/docker.sock` y, en los contenedores de ese proyecto que pidan
//! `/var/run/docker.sock`, el portero pone ese socket en su lugar (y `DOCKER_HOST`).
//!
//! Por ese socket solo se habla desde un proceso de un contenedor del proyecto, y solo se puede:
//! - ver y manejar **sus** contenedores, volúmenes y redes (los del compose del proyecto y los que cree él, que llevan
//!   la etiqueta `crewdeck.docker-de=<proyecto>`); las listas salen filtradas;
//! - crear contenedores con las **mismas reglas del portero** que el resto (nada de carpetas de Crewdeck ni de Docker,
//!   lo especial necesita autorización con el código), y además: solo carpetas que ya monta algún contenedor del
//!   compose del proyecto (con escritura solo si allí la tiene), sin unirse a redes, volúmenes ni procesos de otros;
//! - bajar, construir (con el constructor clásico: con BuildKit el nombre no se ve) y etiquetar imágenes, pero no con
//!   el nombre de una imagen que use otro proyecto o Crewdeck;
//! - nada de prune, commit, load, swarm, plugins, borrar imágenes ni eventos de todo el equipo.
//! Lo que hace queda anotado (registro del ayudante y las últimas acciones en la web).

use super::{campo, campo_mut, decodificar, lista_txt, nombre_valido, repositorio, resolver, responder, texto, Consultar, Contexto, DockerReal, CONEXIONES, DOCKER_REAL, MAX_CONEXIONES};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::Duration;

/// Carpeta de los sockets (una subcarpeta por proyecto). Ningún contenedor la monta salvo la suya.
pub(crate) const DIR: &str = "/run/crewdeck-docker";
/// Dónde ve el contenedor la carpeta de su socket (`DOCKER_HOST=unix:///run/crewdeck-docker/docker.sock`).
pub(crate) const DENTRO: &str = "/run/crewdeck-docker";
/// Etiqueta de lo que crea un proyecto por su socket.
pub(crate) const ETIQUETA: &str = "crewdeck.docker-de";
const COMPOSE: &str = "com.docker.compose.project";
const MAX_ACCIONES: usize = 300;
/// Conexiones a la vez por proyecto (el resto queda para Crewdeck: el portero admite `MAX_CONEXIONES` en total).
const MAX_POR_PROYECTO: usize = 24;
/// Grupo del socket (auditoría 2026-12-31): solo lo tienen los contenedores que lo montan (el portero les añade el
/// grupo); ningún usuario del equipo puede conectar.
const GRUPO: &str = "crewdeck-docker";

static ACTIVOS: Mutex<Option<HashSet<String>>> = Mutex::new(None);
static ACCIONES: Mutex<Vec<Value>> = Mutex::new(Vec::new());

pub(crate) fn dir_de(p: &str) -> PathBuf {
    Path::new(DIR).join(p)
}

pub(crate) fn socket_de(p: &str) -> PathBuf {
    dir_de(p).join("docker.sock")
}

/// gid del grupo del socket; lo crea si falta. None en las pruebas o si no se pudo.
pub(crate) fn grupo() -> Option<u32> {
    if cfg!(test) {
        return None;
    }
    static G: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *G.get_or_init(|| {
        if let Some(g) = crate::ayudante::id_de("/etc/group", GRUPO) {
            return Some(g);
        }
        if let Err(m) = crate::ayudante::orden("groupadd", &["--system", GRUPO], None) {
            eprintln!("Docker vigilado: no se pudo crear el grupo {GRUPO}: {m}");
        }
        crate::ayudante::id_de("/etc/group", GRUPO)
    })
}

/// pidfd del proceso que conectó (SO_PEERPIDFD, Linux 6.5+). Tras leer su cgroup, si sigue vivo, su pid no se pudo
/// reutilizar entre medias (auditoría 2026-12-31).
struct PidFd(i32);

extern "C" {
    fn getsockopt(fd: i32, level: i32, name: i32, val: *mut core::ffi::c_void, len: *mut u32) -> i32;
    fn poll(fds: *mut PollFd, n: u64, espera: i32) -> i32;
    fn close(fd: i32) -> i32;
}

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

impl Drop for PidFd {
    fn drop(&mut self) {
        unsafe { close(self.0) };
    }
}

fn pidfd_de(c: &UnixStream) -> Option<PidFd> {
    use std::os::fd::AsRawFd;
    let mut v: i32 = -1;
    let mut len = std::mem::size_of::<i32>() as u32;
    // SOL_SOCKET = 1, SO_PEERPIDFD = 77.
    let r = unsafe { getsockopt(c.as_raw_fd(), 1, 77, &mut v as *mut i32 as *mut core::ffi::c_void, &mut len) };
    (r == 0 && v >= 0).then_some(PidFd(v))
}

/// Un pidfd se puede leer (POLLIN) cuando su proceso ha terminado. Sin señales: el ayudante no tiene permiso para
/// mandarlas a procesos de otros usuarios (p. ej. un contenedor que corre como 1001), y así no hace falta.
fn sigue_vivo(p: &PidFd) -> bool {
    let mut f = PollFd { fd: p.0, events: 1, revents: 0 };
    let r = unsafe { poll(&mut f, 1, 0) };
    r == 0 || (r > 0 && f.revents & 1 == 0)
}

/// Nombre de proyecto válido para el Docker vigilado (como los de compose: minúsculas, números, `-` y `_`).
pub(crate) fn proyecto_valido(p: &str) -> bool {
    (1..=63).contains(&p.len()) && p.bytes().next().is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Proyecto de un contenedor, volumen o red por sus etiquetas: el de compose o, si lo creó un proyecto por su socket, ese.
pub(crate) fn proyecto_de(labels: &Value) -> Option<String> {
    for k in [COMPOSE, ETIQUETA] {
        if let Some(p) = labels.get(k).and_then(|x| x.as_str()).filter(|p| proyecto_valido(p)) {
            return Some(p.to_string());
        }
    }
    None
}

pub(crate) fn activo(p: &str) -> bool {
    ACTIVOS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.contains(p))
}

fn ahora() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Anota lo que hace (o intenta) un proyecto por su socket: registro del ayudante y la lista de la web.
pub(crate) fn anotar(p: &str, t: String, rechazado: bool) {
    let t = acortar_ids(&t);
    eprintln!("Docker vigilado [{p}]: {}{t}", if rechazado { "RECHAZADO " } else { "" });
    let mut a = ACCIONES.lock().unwrap_or_else(|e| e.into_inner());
    if a.len() >= MAX_ACCIONES {
        a.remove(0);
    }
    a.push(json!({ "proyecto": p, "cuando": ahora(), "texto": t, "rechazado": rechazado }));
}

/// Los ids de 64 caracteres, en sus 12 primeros (como `docker ps`).
fn acortar_ids(t: &str) -> String {
    t.split(' ').map(|w| if w.len() == 64 && w.bytes().all(|b| b.is_ascii_hexdigit()) { &w[..12] } else { w }).collect::<Vec<_>>().join(" ")
}

pub(crate) fn acciones() -> Value {
    let a = ACCIONES.lock().unwrap_or_else(|e| e.into_inner());
    json!(a.iter().rev().take(100).cloned().collect::<Vec<_>>())
}

// =====================================================================================================================
// Sockets
// =====================================================================================================================

/// Abre los sockets de los proyectos de la lista y cierra los demás. Lo llama el ayudante al arrancar y al cambiar.
pub(crate) fn sincronizar(lista: &[String]) {
    let nuevos: HashSet<String> = lista.iter().filter(|p| proyecto_valido(p)).cloned().collect();
    let viejos = {
        let mut g = ACTIVOS.lock().unwrap_or_else(|e| e.into_inner());
        let v = g.clone().unwrap_or_default();
        *g = Some(nuevos.clone());
        v
    };
    for p in viejos.difference(&nuevos) {
        // Despierta su hilo (que ve que ya no está activo y termina) y borra el socket.
        let _ = UnixStream::connect(socket_de(p));
        let _ = std::fs::remove_dir_all(dir_de(p));
        eprintln!("Docker vigilado [{p}]: apagado");
    }
    for p in &nuevos {
        if !viejos.contains(p) || !socket_de(p).exists() {
            abrir(p);
        }
    }
}

fn abrir(p: &str) {
    use std::os::unix::fs::PermissionsExt;
    let d = dir_de(p);
    if std::fs::create_dir_all(&d).is_err() {
        eprintln!("Docker vigilado [{p}]: no se pudo crear {}", d.display());
        return;
    }
    // La carpeta es de root: nadie más puede cambiar el socket por otra cosa.
    let _ = std::os::unix::fs::chown(DIR, Some(0), Some(0));
    let _ = std::os::unix::fs::chown(&d, Some(0), Some(0));
    let _ = std::fs::set_permissions(DIR, std::fs::Permissions::from_mode(0o755));
    let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755));
    let s = socket_de(p);
    let _ = std::fs::remove_file(&s);
    let l = match UnixListener::bind(&s) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("Docker vigilado [{p}]: no se pudo abrir {}: {e}", s.display());
            return;
        }
    };
    // Solo root y el grupo del socket (que el portero añade a los contenedores que lo montan). Además, en cada conexión
    // se comprueba por su cgroup que quien habla es un contenedor del proyecto.
    match grupo() {
        Some(g) => {
            let _ = std::os::unix::fs::chown(&s, Some(0), Some(g));
            let _ = std::fs::set_permissions(&s, std::fs::Permissions::from_mode(0o660));
        }
        None => {
            eprintln!("Docker vigilado [{p}]: sin el grupo {GRUPO}, el socket queda abierto a todos (se sigue comprobando el cgroup)");
            let _ = std::fs::set_permissions(&s, std::fs::Permissions::from_mode(0o666));
        }
    }
    eprintln!("Docker vigilado [{p}]: escuchando en {}", s.display());
    let p = p.to_string();
    let suyas = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    std::thread::spawn(move || {
        for c in l.incoming() {
            if !activo(&p) {
                break;
            }
            let Ok(mut c) = c else { continue };
            let pid = crate::ayudante::peer_pid(&c).unwrap_or(0);
            let pidfd = pidfd_de(&c);
            if !del_proyecto(pid, &p) || pidfd.as_ref().is_some_and(|f| !sigue_vivo(f)) {
                let _ = responder(&mut c, 403, "Docker vigilado: este socket de Docker es solo para los contenedores de su proyecto");
                anotar(&p, format!("conexión de fuera del proyecto (pid {pid})"), true);
                continue;
            }
            drop(pidfd);
            if CONEXIONES.load(Ordering::SeqCst) >= MAX_CONEXIONES || suyas.load(Ordering::SeqCst) >= MAX_POR_PROYECTO {
                let _ = responder(&mut c, 503, "demasiadas conexiones");
                continue;
            }
            CONEXIONES.fetch_add(1, Ordering::SeqCst);
            suyas.fetch_add(1, Ordering::SeqCst);
            let p = p.clone();
            let suyas = suyas.clone();
            std::thread::spawn(move || {
                let _ = super::conexion(c, pid, Some(&p));
                CONEXIONES.fetch_sub(1, Ordering::SeqCst);
                suyas.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
}

/// Id del contenedor de un proceso (por su cgroup: `…/docker-<id>.scope` o `/docker/<id>`). Si hay varios (Docker
/// dentro de Docker), el de más adentro: el último.
fn contenedor_de_pid(pid: i32) -> Option<String> {
    if pid <= 0 {
        return None;
    }
    id_de_cgroup(&std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?)
}

fn id_de_cgroup(s: &str) -> Option<String> {
    let mut id = None;
    for l in s.lines() {
        let ruta = l.splitn(3, ':').nth(2).unwrap_or("");
        for t in ruta.split(['/', '-', '.']) {
            if t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit()) {
                id = Some(t.to_ascii_lowercase());
            }
        }
    }
    id
}

fn del_proyecto(pid: i32, p: &str) -> bool {
    contenedor_de_pid(pid).and_then(|id| DockerReal.get(&format!("/containers/{id}/json"))).is_some_and(|c| proyecto_de(campo(campo(&c, "Config"), "Labels")).as_deref() == Some(p))
}

// =====================================================================================================================
// Qué se puede pedir
// =====================================================================================================================

pub(crate) enum Lista {
    Contenedores,
    Volumenes,
    Redes,
}

pub(crate) enum Permiso {
    Si,
    No(String),
    /// Se lee el cuerpo y se revisa (crear contenedor, volumen o red; conectar a una red).
    Cuerpo,
    /// La respuesta (una lista) sale filtrada.
    Lista(Lista),
}

fn suyo(ruta: &str, p: &str, clave_labels: &[&str]) -> bool {
    let Some(v) = DockerReal.get(ruta) else { return false };
    let mut l = &v;
    for k in clave_labels {
        l = campo(l, k);
    }
    proyecto_de(l).as_deref() == Some(p)
}

pub(crate) fn contenedor_suyo(id: &str, p: &str) -> bool {
    nombre_valido(id) && suyo(&format!("/containers/{id}/json"), p, &["Config", "Labels"])
}

fn volumen_suyo(n: &str, p: &str) -> bool {
    nombre_valido(n) && suyo(&format!("/volumes/{n}"), p, &["Labels"])
}

fn red_de_serie(n: &str) -> bool {
    matches!(n.to_ascii_lowercase().as_str(), "bridge" | "none" | "default")
}

fn red_suya(n: &str, p: &str) -> bool {
    nombre_valido(n) && suyo(&format!("/networks/{n}"), p, &["Labels"])
}

fn reservado(n: &str) -> bool {
    n.trim().trim_start_matches('/').to_ascii_lowercase().starts_with("crewdeck")
}

/// Las imágenes que construye o etiqueta un proyecto llevan su nombre delante (`<p>/…` o `local/<p>…`): así no puede
/// dejar preparada con el nombre de otra app una imagen que se usaría al instalarla (auditoría 2026-12-31).
fn nombre_del_proyecto(img: &str, p: &str) -> bool {
    let r = repositorio(img);
    let resto = r.strip_prefix(&format!("{p}/")).map(|_| "").or_else(|| r.strip_prefix(&format!("local/{p}")));
    resto.is_some_and(|x| x.is_empty() || x.starts_with(['/', '-', '_']))
}

fn imagen_escribible(img: &str, p: &str) -> Permiso {
    if !nombre_del_proyecto(img, p) {
        return Permiso::No(format!("las imágenes que construye o etiqueta el proyecto se llaman {p}/… o local/{p}…, no {img}"));
    }
    imagen_libre(img, p)
}

/// `repo:etiqueta` de una referencia de imagen (sin digest; etiqueta `latest` si no trae).
fn referencia(img: &str) -> String {
    let sin = img.split('@').next().unwrap_or(img);
    let etiqueta = sin.rsplit_once(':').filter(|(_, t)| !t.contains('/')).map(|(_, t)| t.to_string()).unwrap_or_else(|| "latest".into());
    format!("{}:{}", repositorio(sin), etiqueta.to_ascii_lowercase())
}

/// Si escribir la imagen `img` (bajarla, construirla, etiquetarla) cambiaría la de otro: el nombre del contenedor
/// que la usa (de otro proyecto o de Crewdeck). Sin poder comprobarlo, se dice que no.
pub(crate) fn imagen_ajena(img: &str, p: &str) -> Option<String> {
    let r = repositorio(img);
    if r.is_empty() || r.starts_with("crewdeck") {
        return Some("Crewdeck".into());
    }
    let obj = referencia(img);
    let id_actual = DockerReal.get(&format!("/images/{}/json", obj.replace('/', "%2F"))).map(|v| texto(campo(&v, "Id")).to_string()).unwrap_or_default();
    let Some(l) = DockerReal.get("/containers/json?all=1") else { return Some("(no se pudo comprobar)".into()) };
    for c in l.as_array().into_iter().flatten() {
        if proyecto_de(campo(c, "Labels")).as_deref() == Some(p) {
            continue;
        }
        // Si su imagen ya no tiene ese nombre (se volvió a etiquetar o a bajar), la lista enseña el id: el nombre con el
        // que se creó está en Config.Image.
        let mut nombre_img = texto(campo(c, "Image")).to_string();
        if nombre_img.starts_with("sha256:") || nombre_img.is_empty() {
            let id = texto(campo(c, "Id"));
            nombre_img = DockerReal.get(&format!("/containers/{id}/json")).map(|v| texto(campo(campo(&v, "Config"), "Image")).to_string()).unwrap_or_default();
        }
        let misma = referencia(&nombre_img) == obj || (!id_actual.is_empty() && texto(campo(c, "ImageID")) == id_actual);
        if misma {
            let n = lista_txt(campo(c, "Names")).first().cloned().unwrap_or_default();
            return Some(n.trim_start_matches('/').to_string());
        }
    }
    None
}

fn imagen_libre(img: &str, p: &str) -> Permiso {
    match imagen_ajena(img, p) {
        Some(quien) => Permiso::No(format!("la imagen {img} la usa {quien}: usa otro nombre")),
        None => Permiso::Si,
    }
}

/// Valores de un parámetro de la consulta (todos, no solo el primero: `docker build -t a -t b`).
fn valores(consulta: &str, k: &str) -> Vec<String> {
    consulta.split('&').filter_map(|par| par.split_once('=')).filter(|(c, _)| decodificar(c).is_some_and(|c| c.eq_ignore_ascii_case(k))).filter_map(|(_, v)| decodificar(v)).collect()
}

/// Lo que puede pedir un proyecto por su socket (lista blanca). `t`: tramos en minúsculas; `orig`: tal cual.
pub(crate) fn permiso(metodo: &str, t: &[String], q: &HashMap<String, String>, orig: &[String], consulta: &str, p: &str) -> Permiso {
    if !activo(p) {
        return Permiso::No("el Docker vigilado de este proyecto está apagado".into());
    }
    let s: Vec<&str> = t.iter().map(|x| x.as_str()).collect();
    let id = orig.get(1).map(|x| x.as_str()).unwrap_or("");
    let propio = |ok: bool, que: &str| if ok { Permiso::Si } else { Permiso::No(format!("{que} {id} no es de este proyecto")) };
    match (metodo, s.as_slice()) {
        ("GET" | "HEAD", ["_ping"]) | ("GET", ["version"]) | ("GET", ["info"]) => Permiso::Si,
        ("GET", ["containers", "json"]) => Permiso::Lista(Lista::Contenedores),
        // Los nombres `crewdeck…` son de Crewdeck: el portero da cosas por el nombre (la cuenta de un agente en la bóveda a
        // `crewdeck-agente-N`, la red del equipo a `crewdeck-dlna`…). Auditoría 2026-12-31.
        ("POST", ["containers", "create"]) if q.get("name").is_some_and(|n| reservado(n)) => Permiso::No("los nombres que empiezan por «crewdeck» son de Crewdeck".into()),
        ("POST", ["containers", _, "rename"]) if q.get("name").is_some_and(|n| reservado(n)) => Permiso::No("los nombres que empiezan por «crewdeck» son de Crewdeck".into()),
        ("POST", ["containers", "create"]) => Permiso::Cuerpo,
        ("POST", ["containers", "prune"]) => Permiso::No("borrar los contenedores parados de todo el equipo".into()),
        ("GET" | "HEAD", ["containers", _, ..]) => propio(contenedor_suyo(id, p), "el contenedor"),
        ("POST", ["containers", _, a]) if matches!(*a, "start" | "stop" | "restart" | "kill" | "pause" | "unpause" | "wait" | "resize" | "attach" | "exec" | "update" | "rename") => {
            propio(contenedor_suyo(id, p), "el contenedor")
        }
        ("PUT", ["containers", _, "archive"]) | ("DELETE", ["containers", _]) => propio(contenedor_suyo(id, p), "el contenedor"),
        // Los id de exec son aleatorios y solo se crean (arriba) en contenedores del proyecto.
        ("GET", ["exec", _, "json"]) | ("POST", ["exec", _, "start" | "resize"]) => Permiso::Si,
        ("GET", ["images", ..]) | ("GET", ["distribution", ..]) | ("POST", ["auth"]) => Permiso::Si,
        ("POST", ["images", "create"]) => {
            let img = q.get("fromimage").or_else(|| q.get("repo")).cloned().unwrap_or_default();
            if img.is_empty() {
                return Permiso::No("importar una imagen sin nombre".into());
            }
            let img = match q.get("tag").filter(|x| !x.is_empty()) {
                Some(tag) if !img.rsplit('/').next().unwrap_or("").contains(':') => format!("{img}:{tag}"),
                _ => img,
            };
            imagen_libre(&img, p)
        }
        ("POST", ["images", .., "tag"]) => {
            let repo = q.get("repo").cloned().unwrap_or_default();
            let tag = q.get("tag").filter(|x| !x.is_empty()).cloned().unwrap_or_else(|| "latest".into());
            imagen_escribible(&format!("{repo}:{tag}"), p)
        }
        ("POST", ["images", .., "push"]) => Permiso::Si,
        // Solo el constructor clásico: con BuildKit (sesión y gRPC, `version=2`, `outputs`) el nombre de la imagen va
        // dentro de la conexión y no se puede revisar, así que un proyecto podría pisar la imagen de otro.
        ("POST", ["build"]) if q.get("version").is_some_and(|v| v.trim() == "2") || q.contains_key("outputs") => {
            Permiso::No("construir con BuildKit: usa DOCKER_BUILDKIT=0 (con BuildKit Crewdeck no puede revisar el nombre de la imagen)".into())
        }
        ("POST", ["build"]) => {
            for img in valores(consulta, "t") {
                if let Permiso::No(m) = imagen_escribible(&img, p) {
                    return Permiso::No(m);
                }
            }
            Permiso::Si
        }
        ("POST", ["session"]) | ("POST", ["grpc"]) => Permiso::No("construir con BuildKit: usa DOCKER_BUILDKIT=0 (con BuildKit Crewdeck no puede revisar el nombre de la imagen)".into()),
        ("GET", ["volumes"]) => Permiso::Lista(Lista::Volumenes),
        ("GET", ["volumes", n]) | ("DELETE", ["volumes", n]) => {
            if volumen_suyo(n, p) {
                Permiso::Si
            } else {
                Permiso::No(format!("el volumen {n} no es de este proyecto"))
            }
        }
        ("POST", ["volumes", "create"]) | ("POST", ["networks", "create"]) => Permiso::Cuerpo,
        ("GET", ["networks"]) => Permiso::Lista(Lista::Redes),
        ("GET", ["networks", n]) => {
            if red_de_serie(n) || red_suya(n, p) {
                Permiso::Si
            } else {
                Permiso::No(format!("la red {n} no es de este proyecto"))
            }
        }
        ("POST", ["networks", n, "connect" | "disconnect"]) => {
            if (red_de_serie(n) && !n.eq_ignore_ascii_case("none")) || red_suya(n, p) {
                Permiso::Cuerpo
            } else {
                Permiso::No(format!("la red {n} no es de este proyecto"))
            }
        }
        ("DELETE", ["networks", n]) => {
            if red_suya(n, p) {
                Permiso::Si
            } else {
                Permiso::No(format!("la red {n} no es de este proyecto"))
            }
        }
        _ => Permiso::No(format!("{metodo} /{} no se permite con el Docker vigilado", s.join("/"))),
    }
}

// =====================================================================================================================
// Cuerpos
// =====================================================================================================================

/// Pone la etiqueta del proyecto; las reservadas (`com.docker.compose.*`, `crewdeck.*`) no se admiten.
fn etiquetar(v: &mut Value, p: &str) -> Result<(), String> {
    let Some(m) = v.as_object_mut() else { return Err("cuerpo no válido".into()) };
    let clave = m.keys().find(|k| k.eq_ignore_ascii_case("Labels")).cloned().unwrap_or_else(|| "Labels".into());
    let l = m.entry(clave).or_insert_with(|| json!({}));
    if l.is_null() {
        *l = json!({});
    }
    let Some(o) = l.as_object_mut() else { return Err("Labels no válido".into()) };
    // Vacías sí: son las que tapan lo heredado de la imagen (ver `tapar_heredadas`).
    if let Some((k, _)) = o.iter().find(|(k, v)| (k.starts_with("com.docker.compose.") || k.starts_with("crewdeck.")) && v.as_str() != Some("")) {
        return Err(format!("la etiqueta {k} es de Crewdeck o de compose"));
    }
    o.insert(ETIQUETA.into(), json!(p));
    Ok(())
}

/// ¿Etiqueta que decide de qué proyecto es un contenedor?
fn etiqueta_de_proyecto(k: &str) -> bool {
    k.starts_with("com.docker.compose.") || k == ETIQUETA
}

/// Los contenedores heredan las etiquetas de su imagen: una imagen construida por compose lleva
/// `com.docker.compose.project=<otro>`, y una hecha a propósito podría llevar la de cualquier proyecto (o
/// `crewdeck.docker-de`). Así un contenedor pasaría por ser de otro proyecto y su Docker vigilado podría manejarlo.
/// Auditoría 2026-12-31: las que trae la imagen y no pone quien crea se tapan con un valor vacío (no cuenta).
pub(crate) fn tapar_heredadas(v: &mut Value, consulta: &dyn Consultar) {
    let img = texto(campo(v, "Image")).to_string();
    if img.is_empty() || !img.bytes().all(|b| b.is_ascii_alphanumeric() || b"/:._-@".contains(&b)) {
        return;
    }
    let Some(i) = consulta.get(&format!("/images/{img}/json")) else { return };
    let heredadas: Vec<String> = campo(campo(&i, "Config"), "Labels").as_object().map(|o| o.keys().filter(|k| etiqueta_de_proyecto(k)).cloned().collect()).unwrap_or_default();
    if heredadas.is_empty() {
        return;
    }
    let Some(m) = v.as_object_mut() else { return };
    let clave = m.keys().find(|k| k.eq_ignore_ascii_case("Labels")).cloned().unwrap_or_else(|| "Labels".into());
    let l = m.entry(clave).or_insert_with(|| json!({}));
    if !l.is_object() {
        *l = json!({});
    }
    if let Some(o) = l.as_object_mut() {
        for k in heredadas {
            o.entry(k).or_insert_with(|| json!(""));
        }
    }
}

/// Un volumen con nombre que pide un contenedor nuevo: suyo, o se crea ya con su etiqueta.
fn volumen_para(n: &str, p: &str) -> Result<(), String> {
    if !nombre_valido(n) {
        return Err(format!("nombre de volumen no válido: {n}"));
    }
    match DockerReal.get(&format!("/volumes/{n}")) {
        Some(v) if proyecto_de(campo(&v, "Labels")).as_deref() == Some(p) => Ok(()),
        Some(_) => Err(format!("el volumen {n} es de otro proyecto")),
        None => post_real("/volumes/create", &json!({ "Name": n, "Labels": { ETIQUETA: p } })).filter(|c| *c == 201).map(|_| ()).ok_or_else(|| format!("no se pudo crear el volumen {n}")),
    }
}

/// Un POST directo a Docker (para crear con su etiqueta los volúmenes que se piden al crear un contenedor).
fn post_real(ruta: &str, cuerpo: &Value) -> Option<u16> {
    let b = cuerpo.to_string();
    let mut s = UnixStream::connect(DOCKER_REAL).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(20)));
    s.write_all(format!("POST {ruta} HTTP/1.1\r\nHost: docker\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len()).as_bytes()).ok()?;
    let mut r = BufReader::new(s);
    let c = super::leer_cabecera(&mut r).ok()??;
    c.primera.split(' ').nth(1)?.parse().ok()
}

/// Antes de la revisión normal del portero, un `containers/create` que llega por el socket de un proyecto: su etiqueta,
/// y nada que una al contenedor con lo de otro (red, procesos, memoria o volúmenes de otro contenedor; redes y
/// volúmenes con nombre de otro proyecto).
pub(crate) fn preparar_crear(v: &mut Value, p: &str) -> Result<(), String> {
    etiquetar(v, p)?;
    let hc = campo(v, "HostConfig").clone();
    for x in lista_txt(campo(&hc, "VolumesFrom")) {
        let n = x.split(':').next().unwrap_or("");
        if !contenedor_suyo(n, p) {
            return Err(format!("los volúmenes de {n}, que no es de este proyecto"));
        }
    }
    for k in ["NetworkMode", "PidMode", "IpcMode"] {
        let m = texto(campo(&hc, k)).to_string();
        if let Some(id) = m.strip_prefix("container:") {
            if !contenedor_suyo(id, p) {
                return Err(format!("{k} de {id}, que no es de este proyecto"));
            }
        } else if k == "NetworkMode" && !m.is_empty() && !red_de_serie(&m) && !m.eq_ignore_ascii_case("host") && !red_suya(&m, p) {
            return Err(format!("la red {m}, que no es de este proyecto"));
        }
    }
    // Links: meten en el contenedor las variables de entorno (y claves) del otro. Solo a los del proyecto.
    let mut links = lista_txt(campo(&hc, "Links"));
    for (k, ep) in campo(campo(v, "NetworkingConfig"), "EndpointsConfig").as_object().into_iter().flatten() {
        if !red_de_serie(k) && !k.eq_ignore_ascii_case("host") && !red_suya(k, p) {
            return Err(format!("la red {k}, que no es de este proyecto"));
        }
        links.extend(lista_txt(campo(ep, "Links")));
    }
    for l in links {
        let n = l.split(':').next().unwrap_or("").trim_start_matches('/');
        if !contenedor_suyo(n, p) {
            return Err(format!("un enlace (link) a {n}, que no es de este proyecto"));
        }
    }
    for b in lista_txt(campo(&hc, "Binds")) {
        let src = b.split(':').next().unwrap_or("");
        if !src.is_empty() && !src.starts_with('/') {
            volumen_para(src, p)?;
        }
    }
    for m in campo(&hc, "Mounts").as_array().into_iter().flatten() {
        let src = texto(campo(m, "Source"));
        if texto(campo(m, "Type")).eq_ignore_ascii_case("volume") && !src.is_empty() {
            volumen_para(src, p)?;
        }
    }
    Ok(())
}

/// Carpetas (ruta real, con escritura o no) que montan los contenedores del compose del proyecto: lo único del equipo
/// que pueden montar los contenedores que cree por su socket.
fn carpetas_del_proyecto(p: &str, ctx: &Contexto) -> Vec<(PathBuf, bool)> {
    let filtro = json!({ "label": [format!("{COMPOSE}={p}")] }).to_string();
    let cod: String = filtro.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let mut v = vec![];
    for c in DockerReal.get(&format!("/containers/json?all=1&filters={cod}")).as_ref().and_then(|l| l.as_array()).into_iter().flatten() {
        if proyecto_de(campo(c, "Labels")).as_deref() != Some(p) {
            continue;
        }
        for m in campo(c, "Mounts").as_array().into_iter().flatten() {
            if !texto(campo(m, "Type")).eq_ignore_ascii_case("bind") {
                continue;
            }
            let src = PathBuf::from(texto(campo(m, "Source")));
            let real = ctx.anclas.get(&src).cloned().unwrap_or(src);
            if real.starts_with(DIR) || real.as_os_str().is_empty() {
                continue;
            }
            v.push((real, campo(m, "RW").as_bool() != Some(false)));
        }
    }
    v
}

fn dentro_del_proyecto(src: &str, rw: bool, p: &str, permitidas: &[(PathBuf, bool)], ctx: &Contexto) -> Result<(), String> {
    let c = resolver(src).unwrap_or_else(|| PathBuf::from(src));
    let c = ctx.anclas.get(&c).cloned().unwrap_or(c);
    if c.starts_with(dir_de(p)) || permitidas.iter().any(|(x, w)| c.starts_with(x) && (*w || !rw)) {
        return Ok(());
    }
    Err(format!("monta {}{}, que no monta así ningún contenedor del compose del proyecto {p}", c.display(), if rw { " con escritura" } else { "" }))
}

/// Opciones de un volumen que pide un proyecto: sin opciones, tmpfs o un bind de una carpeta del proyecto (NFS, CIFS
/// y el resto, no). Auditoría 2026-12-31: si no, con un volumen bind se saltaría la regla de las carpetas.
pub(crate) fn revisar_opciones(nombre: &str, opts: &Value, p: &str, ctx: &Contexto) -> Result<(), String> {
    let Some(o) = opts.as_object().filter(|o| !o.is_empty()) else { return Ok(()) };
    if let Some((dev, ro)) = super::bind_de_volumen(opts) {
        return dentro_del_proyecto(&dev, !ro, p, &carpetas_del_proyecto(p, ctx), ctx);
    }
    let tipo = o.get("type").and_then(|x| x.as_str()).unwrap_or("");
    if tipo == "tmpfs" && o.get("device").and_then(|x| x.as_str()).is_none_or(|d| d == "tmpfs" || d.is_empty()) {
        return Ok(());
    }
    Err(format!("el volumen {nombre} monta «{tipo}»: por el Docker vigilado solo volúmenes normales, tmpfs o carpetas del proyecto"))
}

/// Tras la revisión normal (las rutas ya son las reales): cada carpeta del equipo tiene que estar dentro de una que ya
/// monte el compose del proyecto, y con escritura solo si allí la tiene.
pub(crate) fn revisar_carpetas(v: &Value, p: &str, ctx: &Contexto) -> Result<(), String> {
    let hc = campo(v, "HostConfig");
    for m in campo(hc, "Mounts").as_array().into_iter().flatten() {
        if texto(campo(m, "Type")).eq_ignore_ascii_case("volume") {
            let o = campo(campo(campo(m, "VolumeOptions"), "DriverConfig"), "Options");
            revisar_opciones(if texto(campo(m, "Source")).is_empty() { "anónimo" } else { texto(campo(m, "Source")) }, o, p, ctx)?;
        }
    }
    let mut pedidas: Vec<(String, bool)> = vec![];
    for b in lista_txt(campo(hc, "Binds")) {
        let partes: Vec<&str> = b.splitn(3, ':').collect();
        if partes[0].starts_with('/') {
            pedidas.push((partes[0].to_string(), !partes.get(2).is_some_and(|o| o.split(',').any(|x| x == "ro"))));
        }
    }
    for m in campo(hc, "Mounts").as_array().into_iter().flatten() {
        if texto(campo(m, "Type")).eq_ignore_ascii_case("bind") {
            pedidas.push((texto(campo(m, "Source")).to_string(), campo(m, "ReadOnly").as_bool() != Some(true)));
        }
    }
    if pedidas.is_empty() {
        return Ok(());
    }
    let permitidas = carpetas_del_proyecto(p, ctx);
    for (src, rw) in pedidas {
        dentro_del_proyecto(&src, rw, p, &permitidas, ctx)?;
    }
    Ok(())
}

/// Volumen o red creados por el socket de un proyecto: con su etiqueta; las redes, solo de tipo bridge.
pub(crate) fn preparar_otro(v: &mut Value, p: &str, red: bool) -> Result<(), String> {
    if red {
        let d = texto(campo(v, "Driver")).to_ascii_lowercase();
        if !d.is_empty() && d != "bridge" {
            return Err(format!("redes con el driver {d} (solo bridge)"));
        }
        if campo(v, "ConfigFrom").is_object() || campo(v, "Scope").as_str().is_some_and(|s| !s.is_empty() && s != "local") {
            return Err("redes que no son locales".into());
        }
    }
    etiquetar(v, p)
}

/// Conectar un contenedor a una red: el contenedor tiene que ser del proyecto.
pub(crate) fn revisar_conectar(v: &Value, p: &str) -> Result<(), String> {
    let c = texto(campo(v, "Container"));
    if contenedor_suyo(c, p) {
        Ok(())
    } else {
        Err(format!("el contenedor {c} no es de este proyecto"))
    }
}

/// En la respuesta de una lista, solo lo del proyecto (y las redes de serie).
pub(crate) fn filtrar(l: &Lista, cuerpo: &[u8], p: &str) -> Vec<u8> {
    let Ok(mut v) = serde_json::from_slice::<Value>(cuerpo) else { return b"[]".to_vec() };
    let es = |x: &Value| proyecto_de(campo(x, "Labels")).as_deref() == Some(p);
    match l {
        Lista::Contenedores => {
            if let Some(a) = v.as_array_mut() {
                a.retain(es);
            }
        }
        Lista::Redes => {
            if let Some(a) = v.as_array_mut() {
                a.retain(|x| es(x) || red_de_serie(texto(campo(x, "Name"))) || texto(campo(x, "Name")) == "host");
            }
        }
        Lista::Volumenes => {
            if let Some(a) = campo_mut(&mut v, "Volumes").and_then(|x| x.as_array_mut()) {
                a.retain(es);
            }
        }
    }
    v.to_string().into_bytes()
}

// =====================================================================================================================
// El socket en los contenedores
// =====================================================================================================================

fn es_socket_docker(s: &str) -> bool {
    s == DOCKER_REAL || s == "/run/docker.sock" || {
        let real = resolver(DOCKER_REAL);
        real.is_some() && resolver(s) == real
    }
}

/// En un contenedor de un proyecto con Docker vigilado: cada montaje de `/var/run/docker.sock` pasa a ser el socket
/// del proyecto, y además se monta su carpeta (solo lectura) en `/run/crewdeck-docker` con `DOCKER_HOST` apuntando
/// ahí (sigue valiendo aunque el ayudante se reinicie y el socket cambie). Devuelve si cambió algo.
pub(crate) fn sustituir_socket(v: &mut Value, p: &str) -> bool {
    let sock = socket_de(p).to_string_lossy().to_string();
    let dir = dir_de(p).to_string_lossy().to_string();
    let mut cambio = false;
    let mut ya_dir = false;
    if let Some(hc) = campo_mut(v, "HostConfig") {
        if let Some(b) = campo_mut(hc, "Binds").and_then(|x| x.as_array_mut()) {
            for x in b.iter_mut() {
                let Some(s) = x.as_str().map(String::from) else { continue };
                let partes: Vec<&str> = s.splitn(3, ':').collect();
                if partes.len() >= 2 && es_socket_docker(partes[0]) {
                    *x = json!(format!("{sock}:{}", partes[1]));
                    cambio = true;
                }
            }
            if cambio {
                b.push(json!(format!("{dir}:{DENTRO}:ro")));
                ya_dir = true;
            }
        }
        let mut en_mounts = false;
        if let Some(ms) = campo_mut(hc, "Mounts").and_then(|x| x.as_array_mut()) {
            for m in ms.iter_mut() {
                if texto(campo(m, "Type")).eq_ignore_ascii_case("bind") && es_socket_docker(texto(campo(m, "Source"))) {
                    if let Some(s) = campo_mut(m, "Source") {
                        *s = json!(sock);
                    }
                    en_mounts = true;
                }
            }
            if en_mounts && !ya_dir {
                ms.push(json!({ "Type": "bind", "Source": dir, "Target": DENTRO, "ReadOnly": true }));
            }
        }
        cambio |= en_mounts;
    }
    if cambio {
        // El grupo del socket (si no, solo root dentro del contenedor podría usarlo).
        if let (Some(g), Some(hc)) = (grupo(), campo_mut(v, "HostConfig").and_then(|x| x.as_object_mut())) {
            let clave = hc.keys().find(|k| k.eq_ignore_ascii_case("GroupAdd")).cloned().unwrap_or_else(|| "GroupAdd".into());
            let e = hc.entry(clave).or_insert_with(|| json!([]));
            if !e.is_array() {
                *e = json!([]);
            }
            if let Some(a) = e.as_array_mut() {
                if !a.iter().any(|x| x.as_str() == Some(&g.to_string())) {
                    a.push(json!(g.to_string()));
                }
            }
        }
        if let Some(m) = v.as_object_mut() {
            let clave = m.keys().find(|k| k.eq_ignore_ascii_case("Env")).cloned().unwrap_or_else(|| "Env".into());
            let e = m.entry(clave).or_insert_with(|| json!([]));
            if !e.is_array() {
                *e = json!([]);
            }
            if let Some(a) = e.as_array_mut() {
                a.retain(|x| !x.as_str().is_some_and(|s| s.starts_with("DOCKER_HOST=")));
                a.push(json!(format!("DOCKER_HOST=unix://{DENTRO}/docker.sock")));
            }
        }
    }
    cambio
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn nombres_y_referencias() {
        assert!(proyecto_valido("compilador") && proyecto_valido("ia_2") && !proyecto_valido("Ia") && !proyecto_valido("-x") && !proyecto_valido("a/b") && !proyecto_valido(""));
        assert_eq!(referencia("local/vega"), "local/vega:latest");
        assert_eq!(referencia("docker.io/library/nginx:1.27"), "nginx:1.27");
        assert_eq!(referencia("registro:5000/app"), "registro:5000/app:latest");
        assert_eq!(referencia("ghcr.io/x/y:main@sha256:abc"), "ghcr.io/x/y:main");
        assert_eq!(proyecto_de(&json!({ "com.docker.compose.project": "compilador" })).as_deref(), Some("compilador"));
        assert_eq!(proyecto_de(&json!({ ETIQUETA: "compilador" })).as_deref(), Some("compilador"));
        assert_eq!(proyecto_de(&json!({ ETIQUETA: "../x" })), None);
    }

    #[test]
    fn etiquetas_reservadas() {
        let mut v = json!({ "Image": "x" });
        etiquetar(&mut v, "p").unwrap();
        assert_eq!(v["Labels"][ETIQUETA], "p");
        for k in ["com.docker.compose.project", "crewdeck.docker-de", "crewdeck.otra"] {
            let mut v = json!({ "Image": "x", "Labels": { k: "q" } });
            assert!(etiquetar(&mut v, "p").is_err(), "{k}");
        }
        let mut v = json!({ "Image": "x", "labels": { "a": "b" } });
        etiquetar(&mut v, "p").unwrap();
        assert_eq!(v["labels"][ETIQUETA], "p");
    }

    #[test]
    fn socket_sustituido() {
        let mut v = json!({ "Image": "x", "Env": ["A=1", "DOCKER_HOST=tcp://1.2.3.4:2375"], "HostConfig": { "Binds": ["/var/run/docker.sock:/var/run/docker.sock", "/mnt/x:/x"] } });
        assert!(sustituir_socket(&mut v, "ab"));
        let b = lista_txt(&v["HostConfig"]["Binds"]);
        assert_eq!(b, vec!["/run/crewdeck-docker/ab/docker.sock:/var/run/docker.sock".to_string(), "/mnt/x:/x".into(), "/run/crewdeck-docker/ab:/run/crewdeck-docker:ro".into()]);
        assert_eq!(lista_txt(&v["Env"]), vec!["A=1".to_string(), "DOCKER_HOST=unix:///run/crewdeck-docker/docker.sock".into()]);
        let mut v = json!({ "Image": "x", "HostConfig": { "Mounts": [{ "Type": "bind", "Source": "/run/docker.sock", "Target": "/s" }] } });
        assert!(sustituir_socket(&mut v, "ab"));
        assert_eq!(v["HostConfig"]["Mounts"][0]["Source"], "/run/crewdeck-docker/ab/docker.sock");
        assert_eq!(v["HostConfig"]["Mounts"][1]["Target"], DENTRO);
        let mut v = json!({ "Image": "x", "HostConfig": { "Binds": ["/mnt/x:/x"] } });
        assert!(!sustituir_socket(&mut v, "ab"));
        assert!(v.get("Env").is_none());
    }

    #[test]
    fn listas_filtradas() {
        let c = json!([{ "Labels": { "com.docker.compose.project": "p" } }, { "Labels": { ETIQUETA: "p" } }, { "Labels": { "com.docker.compose.project": "otro" } }, { "Labels": null }]);
        let f: Value = serde_json::from_slice(&filtrar(&Lista::Contenedores, c.to_string().as_bytes(), "p")).unwrap();
        assert_eq!(f.as_array().unwrap().len(), 2);
        let v = json!({ "Volumes": [{ "Name": "a", "Labels": { ETIQUETA: "p" } }, { "Name": "b", "Labels": {} }], "Warnings": null });
        let f: Value = serde_json::from_slice(&filtrar(&Lista::Volumenes, v.to_string().as_bytes(), "p")).unwrap();
        assert_eq!(f["Volumes"].as_array().unwrap().len(), 1);
        let r = json!([{ "Name": "bridge", "Labels": {} }, { "Name": "fotos", "Labels": { "com.docker.compose.project": "fotos" } }, { "Name": "p_default", "Labels": { "com.docker.compose.project": "p" } }]);
        let f: Value = serde_json::from_slice(&filtrar(&Lista::Redes, r.to_string().as_bytes(), "p")).unwrap();
        assert_eq!(f.as_array().unwrap().len(), 2);
        assert_eq!(filtrar(&Lista::Contenedores, b"no es json", "p"), b"[]".to_vec());
    }

    #[test]
    fn nombres_de_imagen_y_reservados() {
        assert!(nombre_del_proyecto("compilador/vega:1", "compilador"));
        assert!(nombre_del_proyecto("local/compilador-vega", "compilador"));
        assert!(nombre_del_proyecto("local/compilador", "compilador"));
        assert!(!nombre_del_proyecto("local/compiladorx", "compilador"));
        assert!(!nombre_del_proyecto("nginx", "compilador"));
        assert!(!nombre_del_proyecto("local/vega", "compilador"));
        assert!(!nombre_del_proyecto("otro/compilador", "compilador"));
        assert!(reservado("crewdeck-agente-1") && reservado("/Crewdeck-dlna") && reservado("crewdeckx") && !reservado("mi-builder"));
        sincronizar_solo_memoria("nr");
        for r in ["/containers/create?name=crewdeck-agente-1", "/containers/x/rename?name=crewdeck-dlna"] {
            let (t, q, o) = super::super::tramos(r).unwrap();
            assert!(matches!(permiso("POST", &t, &q, &o, "", "nr"), Permiso::No(_)), "{r}");
        }
        let (t, q, o) = super::super::tramos("/images/alpine/tag?repo=nginx&tag=latest").unwrap();
        assert!(matches!(permiso("POST", &t, &q, &o, "repo=nginx&tag=latest", "nr"), Permiso::No(_)));
        let (t, q, o) = super::super::tramos("/build?t=nginx").unwrap();
        assert!(matches!(permiso("POST", &t, &q, &o, "t=nginx", "nr"), Permiso::No(_)));
    }

    #[test]
    fn opciones_de_volumen() {
        let ctx = Contexto::con("/tmp/no-existe-datos-crewdeck", &[]);
        assert!(revisar_opciones("v", &json!({}), "p", &ctx).is_ok());
        assert!(revisar_opciones("v", &Value::Null, "p", &ctx).is_ok());
        assert!(revisar_opciones("v", &json!({ "type": "tmpfs", "device": "tmpfs", "o": "size=10m" }), "p", &ctx).is_ok());
        assert!(revisar_opciones("v", &json!({ "type": "nfs", "device": ":/x", "o": "addr=1.2.3.4" }), "p", &ctx).is_err());
        assert!(revisar_opciones("v", &json!({ "type": "ext4", "device": "/dev/sda1" }), "p", &ctx).is_err());
    }

    #[test]
    fn pidfd_vivo_sin_senales() {
        let (a, _b) = UnixStream::pair().unwrap();
        // Núcleos sin SO_PEERPIDFD (antes de 6.5): no hay pidfd y no se comprueba.
        if let Some(f) = pidfd_de(&a) {
            assert!(sigue_vivo(&f), "el propio proceso está vivo");
        }
    }

    #[test]
    fn ids_cortos() {
        assert_eq!(acortar_ids(&format!("arranca {}", "a".repeat(64))), "arranca aaaaaaaaaaaa");
        assert_eq!(acortar_ids("crea hijo"), "crea hijo");
    }

    #[test]
    fn cgroups() {
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        assert_eq!(id_de_cgroup(&format!("0::/system.slice/docker-{a}.scope\n")), Some(a.clone()));
        assert_eq!(id_de_cgroup(&format!("0::/../docker-{a}.scope/docker/{b}\n")), Some(b.clone()));
        assert_eq!(id_de_cgroup(&format!("12:pids:/docker/{a}\n0::/\n")), Some(a));
        assert_eq!(id_de_cgroup("0::/user.slice/user-1000.slice/session-3.scope\n"), None);
    }

    #[test]
    fn parametros_repetidos() {
        assert_eq!(valores("t=a%3A1&q=1&t=b&T=c", "t"), vec!["a:1".to_string(), "b".into(), "c".into()]);
    }

    #[test]
    fn lista_blanca_sin_activar() {
        let (t, q, o) = super::super::tramos("/v1.47/containers/json").unwrap();
        assert!(matches!(permiso("GET", &t, &q, &o, "", "nadie-activo"), Permiso::No(_)));
    }

    #[test]
    fn lista_blanca() {
        sincronizar_solo_memoria("lb");
        let pide = |m: &str, ruta: &str| {
            let (t, q, o) = super::super::tramos(ruta).unwrap();
            let cons = ruta.split_once('?').map(|x| x.1).unwrap_or("");
            permiso(m, &t, &q, &o, cons, "lb")
        };
        assert!(matches!(pide("GET", "/_ping"), Permiso::Si));
        assert!(matches!(pide("HEAD", "/_ping"), Permiso::Si));
        assert!(matches!(pide("GET", "/v1.47/containers/json?all=1"), Permiso::Lista(Lista::Contenedores)));
        assert!(matches!(pide("POST", "/v1.47/containers/create?name=x"), Permiso::Cuerpo));
        for (m, r) in [
            ("POST", "/containers/prune"),
            ("POST", "/images/prune"),
            ("POST", "/volumes/prune"),
            ("POST", "/networks/prune"),
            ("POST", "/build/prune"),
            ("POST", "/commit?container=fotos-web&repo=x"),
            ("POST", "/session"),
            ("POST", "/grpc"),
            ("POST", "/build?version=2&t=x"),
            ("POST", "/build?outputs=type%3Dimage%2Cname%3Dalpine"),
            ("POST", "/images/load"),
            ("DELETE", "/images/nginx"),
            ("GET", "/events"),
            ("GET", "/system/df"),
            ("POST", "/swarm/init"),
            ("POST", "/plugins/pull"),
            ("GET", "/secrets"),
        ] {
            assert!(matches!(pide(m, r), Permiso::No(_)), "{m} {r}");
        }
    }

    /// Para las pruebas: marca un proyecto como activo sin abrir su socket.
    fn sincronizar_solo_memoria(p: &str) {
        let mut g = ACTIVOS.lock().unwrap_or_else(|e| e.into_inner());
        g.get_or_insert_with(HashSet::new).insert(p.to_string());
    }
}
