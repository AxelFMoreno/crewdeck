//! ¿Quién abre? (modo blindado, DISENO §6.1). El guardia deja abrir lo protegido solo a Crewdeck, y aquí se decide quién
//! es Crewdeck **sin fiarse de nombres** que root puede inventar (el nombre de un cgroup, de una unidad o el uid):
//! - Un proceso es de Crewdeck si, subiendo por sus padres (cada padre nació antes que su hijo, así que un pid reciclado
//!   no cuela), llega al ayudante o a una **raíz verificada**: el `MainPID` que systemd da para `crewdeck.service`
//!   (usuario crewdeck y el mismo binario que el ayudante, por dispositivo e inodo; o el lanzador de systemd que lo
//!   arranca), el `ControlPID` de `docker.service` con el binario de Crewdeck (las anclas del portero) o el `MainPID` de una
//!   unidad que lanzó el ayudante con `systemd-run`, y solo de esa ejecución (su `InvocationID`; otra unidad con el mismo
//!   nombre lanzada después por root no vale). Un proceso huérfano metido a mano en el cgroup de Crewdeck no es el
//!   `MainPID`: no pasa.
//! - Las cuentas de los agentes (`secretos/agentes/<n>`): solo procesos del contenedor `crewdeck-agente-<n>` que **creó el
//!   núcleo** por el portero (registrado por su id), que desciendan de su proceso inicial o de un `docker exec` que
//!   también pidió el núcleo por el portero. Un cgroup con nombre de contenedor, `nsenter`, un `docker exec` de root por
//!   /var/run/docker.sock o un contenedor que root cree con el mismo nombre no pasan.
//! Todo se lee de /proc (en memoria) y, solo cuando un pid no está en la caché, de systemd o de Docker con tiempo límite.

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const CONTENEDORES: &str = "/var/lib/crewdeck-guardia/contenedores.json";
const EJECUCIONES: &str = "/run/crewdeck-guardia/ejecuciones.json";
const LANZADAS: &str = "/run/crewdeck-guardia/unidades.json";
const DOCKER_REAL: &str = "/var/run/docker.sock";
const EXES_SYSTEMD: [&str; 4] = ["/usr/lib/systemd/systemd-executor", "/lib/systemd/systemd-executor", "/usr/lib/systemd/systemd", "/lib/systemd/systemd"];

// =====================================================================================================================
// /proc
// =====================================================================================================================

/// (ppid, inicio en ticks desde el arranque) de /proc/<pid>/stat. El nombre puede llevar espacios y paréntesis.
pub(crate) fn stat_de(pid: i32) -> Option<(i32, u64)> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let resto = &s[s.rfind(')')? + 1..];
    let c: Vec<&str> = resto.split_whitespace().collect();
    Some((c.get(1)?.parse().ok()?, c.get(19)?.parse().ok()?))
}

pub(crate) fn exe_de(pid: i32) -> String {
    std::fs::read_link(format!("/proc/{pid}/exe")).map(|p| p.to_string_lossy().trim_end_matches(" (deleted)").to_string()).unwrap_or_default()
}

/// Dispositivo e inodo del ejecutable de verdad (sigue el enlace mágico: vale aunque lo hayan borrado o renombrado).
fn exe_id(pid: i32) -> Option<(u64, u64)> {
    std::fs::metadata(format!("/proc/{pid}/exe")).ok().map(|m| (m.dev(), m.ino()))
}

pub(crate) fn uid_de(pid: i32) -> Option<u32> {
    std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?.lines().find(|l| l.starts_with("Uid:"))?.split_whitespace().nth(1)?.parse().ok()
}

/// Ruta completa del cgroup v2 del proceso («/system.slice/crewdeck.service»).
pub(crate) fn cgroup_de(pid: i32) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok().and_then(|s| s.lines().find_map(|l| l.strip_prefix("0::").map(|p| p.trim().to_string()))).unwrap_or_default()
}

/// La unidad de systemd del sistema a la que pertenece el cgroup, solo si es exactamente `/system.slice/<unidad>`.
fn unidad_sistema(cg: &str) -> Option<&str> {
    cg.strip_prefix("/system.slice/").filter(|u| !u.is_empty() && !u.contains('/'))
}

/// El id de contenedor de Docker de un cgroup (`…/docker-<64 hex>.scope` o `…/docker/<64 hex>`), solo como pista.
pub(crate) fn contenedor_de_cgroup(cg: &str) -> Option<String> {
    let u = cg.rsplit('/').next().unwrap_or("");
    let id = u.strip_prefix("docker-").and_then(|x| x.strip_suffix(".scope")).unwrap_or(u);
    (id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| id.to_ascii_lowercase())
}

// =====================================================================================================================
// Raíces verificadas con systemd
// =====================================================================================================================

#[derive(Clone, Default, Debug)]
struct Unidad {
    main: i32,
    control: i32,
    invocacion: String,
    reinicios: u64,
    activa: bool,
}

/// Unidad lanzada por el ayudante: se acepta la primera ejecución que se vea (dentro del primer minuto) y sus
/// reinicios automáticos (más `NRestarts`); cuando la unidad termina, se olvida.
#[derive(Clone, Debug)]
struct Lanzada {
    desde: Instant,
    invocacion: Option<String>,
    reinicios: u64,
}

struct Raices {
    unidades: HashMap<String, Unidad>,
    lanzadas: HashMap<String, Lanzada>,
    ultima: Option<Instant>,
    mi_exe: Option<(u64, u64)>,
    uid_crewdeck: u32,
}

static RAICES: Mutex<Option<Raices>> = Mutex::new(None);

fn raices<X>(f: impl FnOnce(&mut Raices) -> X) -> X {
    let mut g = RAICES.lock().unwrap_or_else(|e| e.into_inner());
    let r = g.get_or_insert_with(|| Raices {
        unidades: HashMap::new(),
        // Las que siguen en marcha de antes de reiniciar el ayudante (una nube montada), con su ejecución.
        lanzadas: std::fs::read(LANZADAS)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v.as_object().cloned())
            .into_iter()
            .flatten()
            .map(|(k, v)| (k, Lanzada { desde: Instant::now(), invocacion: v["inv"].as_str().map(String::from), reinicios: v["n"].as_u64().unwrap_or(0) }))
            .collect(),
        ultima: None,
        mi_exe: exe_id(std::process::id() as i32),
        uid_crewdeck: crate::ayudante::id_de("/etc/passwd", "crewdeck").unwrap_or(u32::MAX),
    });
    f(r)
}

/// Lee de systemd lo que hace falta de varias unidades (una sola llamada, con tiempo límite).
fn systemctl_show(unidades: &[String]) -> HashMap<String, Unidad> {
    let mut args: Vec<String> = ["show", "-p", "Id", "-p", "MainPID", "-p", "ControlPID", "-p", "InvocationID", "-p", "NRestarts", "-p", "ActiveState", "--"].iter().map(|s| s.to_string()).collect();
    args.extend(unidades.iter().cloned());
    let Some(txt) = con_tiempo("systemctl", &args, Duration::from_secs(3)) else { return HashMap::new() };
    leer_show(&txt)
}

fn leer_show(txt: &str) -> HashMap<String, Unidad> {
    let mut m = HashMap::new();
    for bloque in txt.split("\n\n") {
        let mut id = String::new();
        let mut u = Unidad::default();
        for l in bloque.lines() {
            let Some((k, v)) = l.split_once('=') else { continue };
            match k {
                "Id" => id = v.to_string(),
                "MainPID" => u.main = v.parse().unwrap_or(0),
                "ControlPID" => u.control = v.parse().unwrap_or(0),
                "InvocationID" => u.invocacion = v.to_string(),
                "NRestarts" => u.reinicios = v.parse().unwrap_or(0),
                "ActiveState" => u.activa = matches!(v, "active" | "activating" | "deactivating" | "reloading" | "refreshing"),
                _ => {}
            }
        }
        if !id.is_empty() {
            m.insert(id, u);
        }
    }
    m
}

/// Ejecuta una orden con un tiempo límite (si se cuelga, se mata). None si falla.
fn con_tiempo(prog: &str, args: &[String], limite: Duration) -> Option<String> {
    let mut h = std::process::Command::new(prog)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .env("LANG", "C")
        .env("SYSTEMD_PAGER", "")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let fin = Instant::now() + limite;
    loop {
        match h.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < fin => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = h.kill();
                let _ = h.wait();
                return None;
            }
        }
    }
    let mut s = String::new();
    h.stdout.take()?.read_to_string(&mut s).ok()?;
    Some(s)
}

/// Vuelve a preguntar a systemd (como mucho cada 200 ms si `forzar`, si no cada 2 s).
pub(crate) fn refrescar(forzar: bool) {
    let (toca, lista) = raices(|r| {
        let toca = r.ultima.is_none_or(|t| t.elapsed() >= if forzar { Duration::from_millis(200) } else { Duration::from_secs(2) });
        let mut l: Vec<String> = vec!["crewdeck.service".into(), "docker.service".into()];
        l.extend(r.lanzadas.keys().cloned());
        (toca, l)
    });
    if !toca {
        return;
    }
    let vistas = systemctl_show(&lista);
    raices(|r| {
        r.ultima = Some(Instant::now());
        let mut fuera = vec![];
        for (n, l) in r.lanzadas.iter_mut() {
            match vistas.get(n) {
                Some(u) if u.activa && !u.invocacion.is_empty() => match &l.invocacion {
                    None if l.desde.elapsed() < Duration::from_secs(60) => {
                        l.invocacion = Some(u.invocacion.clone());
                        l.reinicios = u.reinicios;
                    }
                    None => fuera.push(n.clone()),
                    Some(i) if *i == u.invocacion => {}
                    // Otra ejecución: solo si es un reinicio automático de la misma unidad (Restart=).
                    Some(_) if u.reinicios > l.reinicios => {
                        l.invocacion = Some(u.invocacion.clone());
                        l.reinicios = u.reinicios;
                    }
                    Some(_) => {
                        avisar_luego("unidad_suplantada", format!("Apareció otra unidad {n} que no lanzó Crewdeck (alguien la lanzó con el mismo nombre): no podrá abrir nada protegido"), json!({ "unidad": n }), format!("supl:{n}"));
                        fuera.push(n.clone());
                    }
                },
                _ if l.desde.elapsed() < Duration::from_secs(60) && l.invocacion.is_none() => {}
                _ => fuera.push(n.clone()),
            }
        }
        for n in fuera {
            r.lanzadas.remove(&n);
        }
        r.unidades = vistas;
        // Nunca se escribe desde aquí: lo puede llamar el hilo que decide, y escribir en algo protegido lo bloquearía.
        SUCIO.store(true, std::sync::atomic::Ordering::Relaxed);
    });
}

/// Avisos que salen de algo que puede correr en el hilo que decide: se anotan después, desde el vigía.
static PENDIENTES: Mutex<Vec<(&'static str, String, Value, String)>> = Mutex::new(Vec::new());

fn avisar_luego(tipo: &'static str, texto: String, detalle: Value, grupo: String) {
    let mut p = PENDIENTES.lock().unwrap_or_else(|e| e.into_inner());
    if p.len() < 50 {
        p.push((tipo, texto, detalle, grupo));
    }
}

static SUCIO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Carga lo guardado (antes de poner el guardia) y lo deja en memoria.
pub fn cargar() {
    raices(|_| ());
    agentes(|_| ());
}

fn guardar_lanzadas(r: &Raices) {
    let v: serde_json::Map<String, Value> = r.lanzadas.iter().map(|(k, l)| (k.clone(), json!({ "inv": l.invocacion, "n": l.reinicios }))).collect();
    let v = Value::Object(v);
    if std::fs::read(LANZADAS).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).as_ref() != Some(&v) {
        guardar(LANZADAS, &v);
    }
}

/// El ayudante va a lanzar esta unidad con systemd-run: su primera ejecución podrá abrir lo protegido.
pub fn lanzar_unidad(nombre: &str) {
    let n = if nombre.ends_with(".service") { nombre.to_string() } else { format!("{nombre}.service") };
    raices(|r| {
        r.lanzadas.insert(n, Lanzada { desde: Instant::now(), invocacion: None, reinicios: 0 });
        guardar_lanzadas(r);
    });
}

/// El MainPID de unas unidades (las que estén en marcha).
pub fn pids_principales(unidades: &[&str]) -> Vec<i32> {
    let l: Vec<String> = unidades.iter().map(|s| s.to_string()).collect();
    systemctl_show(&l).values().filter(|u| u.activa && u.main > 1).map(|u| u.main).collect()
}

/// Procesos raíz cuyo entorno y memoria se protegen (con sus hijos): el ayudante, el núcleo, las unidades que lanzó
/// el ayudante y, de los contenedores de los agentes, su proceso inicial y los `docker exec` del núcleo.
pub fn pids_protegidos() -> Vec<i32> {
    let mut v = vec![std::process::id() as i32];
    raices(|r| {
        if let Some(u) = r.unidades.get("crewdeck.service") {
            v.push(u.main);
        }
        for n in r.lanzadas.keys() {
            if let Some(u) = r.unidades.get(n) {
                v.push(u.main);
            }
        }
    });
    let ids: Vec<String> = agentes(|a| a.contenedores.keys().cloned().collect());
    for id in ids {
        // El shim del contenedor: de él cuelgan su proceso inicial y todos los `docker exec` desde el primer instante.
        if let Some((p, _)) = pid_inicial(&id) {
            v.push(p);
            if let Some((shim, _)) = stat_de(p) {
                if exe_de(shim).contains("containerd-shim") {
                    v.push(shim);
                }
            }
        }
    }
    v.retain(|p| *p > 1);
    v
}

/// El núcleo según systemd (si ya se leyó y no se descartó).
pub fn pid_nucleo() -> Option<i32> {
    raices(|r| r.unidades.get("crewdeck.service").map(|u| u.main).filter(|p| *p > 1))
}

/// ¿Es `pid` (con ese inicio) la raíz de su unidad según systemd? Si no está en lo último que se leyó, vuelve a mirar.
fn es_raiz(unidad: &str, pid: i32, control: bool) -> bool {
    let mira = || {
        raices(|r| {
            let Some(u) = r.unidades.get(unidad) else { return false };
            let ok_pid = u.main == pid || (control && u.control == pid);
            let ok_lanzada = match r.lanzadas.get(unidad) {
                None => matches!(unidad, "crewdeck.service" | "docker.service"),
                Some(l) => l.invocacion.as_deref().is_none_or(|i| i == u.invocacion),
            };
            ok_pid && ok_lanzada
        })
    };
    if mira() {
        return true;
    }
    refrescar(true);
    mira()
}

/// ¿El ejecutable del proceso es el binario de Crewdeck (el mismo que este ayudante, o el instalado ahora)?
fn es_binario_crewdeck(pid: i32) -> bool {
    let Some(e) = exe_id(pid) else { return false };
    let mio = raices(|r| r.mi_exe);
    mio == Some(e) || std::fs::metadata("/usr/local/bin/crewdeck").is_ok_and(|m| (m.dev(), m.ino()) == e)
}

/// La raíz de una cadena (su padre es systemd): ¿es una raíz legítima de Crewdeck?
pub(crate) fn raiz_permitida(r: i32) -> bool {
    let cg = cgroup_de(r);
    let Some(u) = unidad_sistema(&cg) else { return false };
    match u {
        "crewdeck.service" => {
            es_raiz(u, r, false) && ((uid_de(r) == Some(raices(|x| x.uid_crewdeck)) && es_binario_crewdeck(r)) || EXES_SYSTEMD.contains(&exe_de(r).as_str()))
        }
        // `crewdeck portero-anclas`, que lanza el drop-in de docker.service antes de arrancar Docker.
        "docker.service" => es_raiz(u, r, true) && es_binario_crewdeck(r),
        _ => raices(|x| x.lanzadas.contains_key(u)) && es_raiz(u, r, false),
    }
}

/// Sube por los padres de `pid` mientras cada padre haya nacido antes que su hijo (un pid reciclado se corta) y llama a
/// `f` con cada uno; para en cuanto `f` devuelve algo o se llega a systemd. Al final comprueba que `pid` sigue siendo el
/// mismo proceso.
pub(crate) fn subir<X>(pid: i32, mut f: impl FnMut(i32, i32) -> Option<X>) -> Option<X> {
    let (_, inicio0) = stat_de(pid)?;
    let mut cur = pid;
    let mut inicio = inicio0;
    let mut res = None;
    for _ in 0..64 {
        let Some((ppid, ini)) = stat_de(cur) else { break };
        if ini > inicio {
            break; // el pid se reutilizó entre dos lecturas
        }
        inicio = ini;
        if let Some(x) = f(cur, ppid) {
            res = Some(x);
            break;
        }
        if ppid <= 1 {
            break;
        }
        cur = ppid;
    }
    (stat_de(pid).map(|s| s.1) == Some(inicio0)).then_some(res).flatten()
}

/// ¿El proceso es Crewdeck o desciende de Crewdeck? (`mi_pid`: el ayudante).
pub(crate) fn de_crewdeck(pid: i32, mi_pid: i32) -> bool {
    if pid == mi_pid {
        return true;
    }
    subir(pid, |cur, ppid| {
        if cur == mi_pid {
            Some(true)
        } else if ppid <= 1 {
            Some(raiz_permitida(cur))
        } else {
            None
        }
    })
    .unwrap_or(false)
}

/// ¿Ese pid es el núcleo (o un hijo suyo)? Para registrar lo que pide el núcleo por el portero.
pub fn es_nucleo(pid: i32) -> bool {
    pid > 1 && de_crewdeck(pid, std::process::id() as i32) && pid != std::process::id() as i32
}

/// Revisión de fondo (la llama el vigía cada pocos segundos): systemd, el entorno del núcleo y el final del núcleo.
pub fn revisar_fondo() {
    let pend: Vec<_> = std::mem::take(&mut *PENDIENTES.lock().unwrap_or_else(|e| e.into_inner()));
    for (t, x, d, g) in pend {
        crate::guardia::anotar(t, true, &x, d, Some(g));
    }
    if SUCIO.swap(false, std::sync::atomic::Ordering::Relaxed) {
        raices(|r| guardar_lanzadas(r));
    }
    let antes = raices(|r| r.unidades.get("crewdeck.service").map(|u| u.main).unwrap_or(0));
    refrescar(false);
    let ahora = raices(|r| r.unidades.get("crewdeck.service").map(|u| u.main).unwrap_or(0));
    if antes > 0 && ahora != antes {
        // Por si el hilo que espera al núcleo (esperar_nucleo) no lo vio: lo que diga systemd ahora.
        avisar_fin(antes);
    }
    lanzar_espera(ahora);
    if ahora > 0 {
        // Bibliotecas inyectadas en el núcleo (LD_PRELOAD en una unidad o drop-in): se avisa y deja de ser de fiar.
        if let Ok(b) = std::fs::read(format!("/proc/{ahora}/environ")) {
            let malas: Vec<String> = b.split(|x| *x == 0).filter_map(|v| std::str::from_utf8(v).ok()).filter(|v| ["LD_PRELOAD=", "LD_LIBRARY_PATH=", "LD_AUDIT="].iter().any(|p| v.starts_with(p))).map(|v| v.split('=').next().unwrap_or("").to_string()).collect();
            if !malas.is_empty() {
                crate::guardia::anotar("nucleo_inyectado", true, &format!("El núcleo arrancó con {} en su entorno: alguien quiere meterle código. No podrá abrir nada protegido hasta que se quite", malas.join(", ")), Value::Null, Some("ld_preload".into()));
                raices(|r| {
                    if let Some(u) = r.unidades.get_mut("crewdeck.service") {
                        u.main = 0;
                    }
                    r.ultima = Some(Instant::now() + Duration::from_secs(5));
                });
            }
        }
    }
}

/// Texto del aviso si el núcleo terminó mal (None si terminó bien o lo pararon de forma normal).
/// El último núcleo cuyo final ya se miró (para no avisar dos veces).
static FIN_VISTO: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
static ESPERANDO: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// Cómo terminó el núcleo `pid` según systemd (una señal, un volcado o el perro guardián son avisos). Hay que mirarlo
/// antes de que lo vuelva a arrancar (RestartSec=3): después, Result vuelve a «success».
fn avisar_fin(pid: i32) {
    if FIN_VISTO.swap(pid, std::sync::atomic::Ordering::SeqCst) == pid {
        return;
    }
    let r = con_tiempo("systemctl", &["show".into(), "-p".into(), "Result".into(), "-p".into(), "ExecMainCode".into(), "-p".into(), "ExecMainStatus".into(), "crewdeck.service".into()], Duration::from_secs(3)).unwrap_or_default();
    let campo = |k: &str| r.lines().find_map(|l| l.strip_prefix(&format!("{k}="))).unwrap_or("").to_string();
    if let Some(t) = motivo_fin(&campo("Result"), &campo("ExecMainCode"), &campo("ExecMainStatus")) {
        crate::guardia::anotar("nucleo_terminado", true, &t, json!({ "resultado": campo("Result"), "estado": campo("ExecMainStatus") }), Some(format!("nucleo_fin:{}", campo("Result"))));
    }
}

/// Un hilo que espera (pidfd) a que termine el núcleo `pid` y mira enseguida por qué.
fn lanzar_espera(pid: i32) {
    if pid <= 0 || ESPERANDO.swap(pid, std::sync::atomic::Ordering::SeqCst) == pid {
        return;
    }
    std::thread::spawn(move || {
        extern "C" {
            fn syscall(n: i64, ...) -> i64;
            fn close(fd: i32) -> i32;
        }
        let fd = unsafe { syscall(434, pid, 0) } as i32; // pidfd_open
        if fd < 0 {
            return;
        }
        let mut p = crate::guardia::ffi::PollFd { fd, events: 1, revents: 0 };
        loop {
            let r = unsafe { crate::guardia::ffi::poll(&mut p, 1, -1) };
            if r > 0 || (r < 0 && std::io::Error::last_os_error().raw_os_error() != Some(4)) {
                break;
            }
        }
        unsafe { close(fd) };
        std::thread::sleep(Duration::from_millis(300));
        avisar_fin(pid);
    });
}

pub(crate) fn motivo_fin(resultado: &str, codigo: &str, estado: &str) -> Option<String> {
    match resultado {
        "watchdog" => Some("El núcleo de Crewdeck dejó de responder y systemd lo reinició (¿alguien lo congeló con SIGSTOP?)".into()),
        "core-dump" => Some(format!("El núcleo de Crewdeck terminó con un volcado de memoria (señal {estado}); el núcleo no deja volcar su memoria, pero alguien le mandó esa señal")),
        "signal" => Some(format!("El núcleo de Crewdeck terminó por la señal {estado} (alguien lo mató)")),
        _ if codigo == "killed" || codigo == "dumped" => Some(format!("El núcleo de Crewdeck terminó por la señal {estado}")),
        _ => None,
    }
}

// =====================================================================================================================
// Contenedores de los agentes
// =====================================================================================================================

#[derive(Default)]
struct Agentes {
    /// id del contenedor → n del agente (creados por el núcleo por el portero).
    contenedores: HashMap<String, i64>,
    /// id de un `docker exec` → id del contenedor (pedidos por el núcleo por el portero).
    ejecuciones: HashMap<String, String>,
    /// Caché: id del contenedor → (pid inicial, su inicio); id de exec → (pid, inicio).
    pid_contenedor: HashMap<String, (i32, u64)>,
    pid_exec: HashMap<String, (i32, u64)>,
    cargado: bool,
}

static AGENTES: Mutex<Option<Agentes>> = Mutex::new(None);

fn agentes<X>(f: impl FnOnce(&mut Agentes) -> X) -> X {
    let mut g = AGENTES.lock().unwrap_or_else(|e| e.into_inner());
    let a = g.get_or_insert_with(Agentes::default);
    if !a.cargado {
        a.cargado = true;
        let leer = |r: &str| std::fs::read(r).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        if let Some(v) = leer(CONTENEDORES) {
            a.contenedores = v.as_object().into_iter().flatten().filter_map(|(k, n)| Some((k.clone(), n.as_i64()?))).collect();
        }
        if let Some(v) = leer(EJECUCIONES) {
            a.ejecuciones = v.as_object().into_iter().flatten().filter_map(|(k, c)| Some((k.clone(), c.as_str()?.to_string()))).collect();
        }
    }
    f(a)
}

fn guardar(ruta: &str, v: &Value) {
    if let Some(d) = std::path::Path::new(ruta).parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = format!("{ruta}.tmp");
    let _ = std::fs::remove_file(&tmp);
    if std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).and_then(|mut f| f.write_all(v.to_string().as_bytes())).is_ok() {
        let _ = std::fs::rename(&tmp, ruta);
    }
}

fn es_id(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// El portero creó, para el núcleo, el contenedor `crewdeck-agente-<n>` con ese id.
pub fn registrar_contenedor(id: &str, n: i64) {
    if !es_id(id) || n <= 0 {
        return;
    }
    let v = agentes(|a| {
        a.contenedores.retain(|_, x| *x != n);
        a.contenedores.insert(id.to_ascii_lowercase(), n);
        json!(a.contenedores)
    });
    guardar(CONTENEDORES, &v);
}

/// El portero creó, para el núcleo, un `docker exec` en ese contenedor.
pub fn registrar_exec(exec: &str, contenedor: &str) {
    if !es_id(exec) {
        return;
    }
    // El contenedor puede venir por nombre: se guarda su id.
    let id = if es_id(contenedor) { contenedor.to_ascii_lowercase() } else { docker_get(&format!("/containers/{contenedor}/json")).and_then(|v| v["Id"].as_str().map(String::from)).unwrap_or_default() };
    if id.is_empty() || !agentes(|a| a.contenedores.contains_key(&id)) {
        return;
    }
    let v = agentes(|a| {
        a.ejecuciones.insert(exec.to_ascii_lowercase(), id);
        if a.ejecuciones.len() > 2000 {
            // Las más viejas ya terminaron: se queda la mitad (el orden del mapa no importa, se piden otra vez si falta).
            let sobran: Vec<String> = a.ejecuciones.keys().take(1000).cloned().collect();
            for k in sobran {
                a.ejecuciones.remove(&k);
                a.pid_exec.remove(&k);
            }
        }
        json!(a.ejecuciones)
    });
    guardar(EJECUCIONES, &v);
}

/// Primera vez con esta versión (no hay registro): los contenedores de agentes que ya existen se dan por buenos.
pub fn sembrar_contenedores() {
    if std::path::Path::new(CONTENEDORES).exists() {
        return;
    }
    let Some(l) = docker_get("/containers/json?all=1&filters=%7B%22label%22%3A%5B%22crewdeck.agente%3D1%22%5D%7D") else { return };
    let mut n_reg = 0;
    for c in l.as_array().into_iter().flatten() {
        let id = c["Id"].as_str().unwrap_or("");
        let n = c["Names"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).find_map(crate::portero::agente_de_nombre);
        if let Some(n) = n {
            registrar_contenedor(id, n);
            n_reg += 1;
        }
    }
    if n_reg == 0 {
        guardar(CONTENEDORES, &json!({}));
    }
}

/// GET a Docker de verdad (otra conexión, con tiempo límite corto: lo puede llamar el hilo que decide).
fn docker_get(ruta: &str) -> Option<Value> {
    if !ruta.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    let mut s = std::os::unix::net::UnixStream::connect(DOCKER_REAL).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_millis(1500)));
    let _ = s.set_write_timeout(Some(Duration::from_millis(1500)));
    s.write_all(format!("GET {ruta} HTTP/1.0\r\nHost: docker\r\n\r\n").as_bytes()).ok()?;
    let mut b = Vec::new();
    s.take(4 << 20).read_to_end(&mut b).ok()?;
    let fin = b.windows(4).position(|w| w == b"\r\n\r\n")?;
    let cab = String::from_utf8_lossy(&b[..fin]);
    if !cab.split(' ').nth(1).is_some_and(|c| c == "200") {
        return None;
    }
    serde_json::from_slice(&b[fin + 4..]).ok()
}

/// Pid inicial del contenedor (y su inicio), con caché.
fn pid_inicial(id: &str) -> Option<(i32, u64)> {
    if let Some(p) = agentes(|a| a.pid_contenedor.get(id).copied()).filter(|(p, i)| stat_de(*p).map(|s| s.1) == Some(*i)) {
        return Some(p);
    }
    let v = docker_get(&format!("/containers/{id}/json"))?;
    let pid = v["State"]["Pid"].as_i64().filter(|p| *p > 1)? as i32;
    let ini = stat_de(pid)?.1;
    agentes(|a| a.pid_contenedor.insert(id.to_string(), (pid, ini)));
    Some((pid, ini))
}

/// Pids de los `docker exec` del núcleo en ese contenedor (los que siguen en marcha).
fn pids_exec(contenedor: &str) -> Vec<(i32, u64)> {
    let ids: Vec<String> = agentes(|a| a.ejecuciones.iter().filter(|(_, c)| *c == contenedor).map(|(e, _)| e.clone()).collect());
    let mut v = vec![];
    for e in ids {
        if let Some(p) = agentes(|a| a.pid_exec.get(&e).copied()).filter(|(p, i)| stat_de(*p).map(|s| s.1) == Some(*i)) {
            v.push(p);
            continue;
        }
        match docker_get(&format!("/exec/{e}/json")) {
            Some(x) if x["Running"] == true => {
                if let Some(pid) = x["Pid"].as_i64().filter(|p| *p > 1).map(|p| p as i32) {
                    if let Some((_, ini)) = stat_de(pid) {
                        agentes(|a| a.pid_exec.insert(e.clone(), (pid, ini)));
                        v.push((pid, ini));
                    }
                }
            }
            Some(_) => {}
            None => {
                agentes(|a| {
                    a.ejecuciones.remove(&e);
                    a.pid_exec.remove(&e);
                });
            }
        }
    }
    v
}

/// ¿El proceso `pid` es del contenedor del agente `n` (creado por el núcleo) y desciende de su proceso inicial o de un
/// `docker exec` del núcleo?
pub(crate) fn de_agente(pid: i32, n: i64) -> bool {
    let Some(id) = contenedor_de_cgroup(&cgroup_de(pid)) else { return false };
    if agentes(|a| a.contenedores.get(&id).copied()) != Some(n) {
        return false;
    }
    let Some((init, init_ini)) = pid_inicial(&id) else { return false };
    let shim = stat_de(init).map(|s| s.0).unwrap_or(0);
    // Sube hasta el proceso inicial (bien) o hasta un hijo del shim del contenedor (un `docker exec`: tiene que ser uno
    // del núcleo). Si llega a systemd sin pasar por el shim, viene de fuera (nsenter…).
    let raiz = subir(pid, |cur, ppid| {
        if cur == init {
            Some(Some((cur, true)))
        } else if ppid == shim && shim > 1 {
            Some(Some((cur, false)))
        } else if ppid <= 1 {
            Some(None)
        } else {
            None
        }
    })
    .flatten();
    match raiz {
        Some((p, true)) => stat_de(p).map(|s| s.1) == Some(init_ini),
        Some((p, false)) => {
            let ini = stat_de(p).map(|s| s.1);
            pids_exec(&id).iter().any(|(x, i)| *x == p && Some(*i) == ini)
        }
        None => false,
    }
}

/// Contenedores registrados que ya no existen: fuera (lo llama el vigía de vez en cuando).
pub fn limpiar_contenedores() {
    let ids: Vec<String> = agentes(|a| a.contenedores.keys().cloned().collect());
    let mut quitar = HashSet::new();
    for id in ids {
        if std::os::unix::net::UnixStream::connect(DOCKER_REAL).is_ok() && docker_get(&format!("/containers/{id}/json")).is_none() {
            // Puede ser un fallo pasajero: solo si Docker contesta a otra cosa.
            if docker_get("/_ping").is_some() || docker_get("/version").is_some() {
                quitar.insert(id);
            }
        }
    }
    if !quitar.is_empty() {
        let v = agentes(|a| {
            a.contenedores.retain(|k, _| !quitar.contains(k));
            a.pid_contenedor.retain(|k, _| !quitar.contains(k));
            a.ejecuciones.retain(|_, c| !quitar.contains(c));
            json!(a.contenedores)
        });
        guardar(CONTENEDORES, &v);
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn nombres_que_no_valen() {
        // Solo la unidad exacta de system.slice: un cgroup con el mismo nombre en otro sitio no es esa unidad.
        assert_eq!(unidad_sistema("/system.slice/crewdeck.service"), Some("crewdeck.service"));
        assert_eq!(unidad_sistema("/crewdeck.service"), None);
        assert_eq!(unidad_sistema("/user.slice/user-1000.slice/session-3.scope/crewdeck.service"), None);
        assert_eq!(unidad_sistema("/system.slice/crewdeck.service/sub"), None);
        assert_eq!(unidad_sistema("/system.slice/"), None);
        let id = "a".repeat(64);
        assert_eq!(contenedor_de_cgroup(&format!("/system.slice/docker-{id}.scope")).as_deref(), Some(id.as_str()));
        assert_eq!(contenedor_de_cgroup(&format!("/docker/{id}")).as_deref(), Some(id.as_str()));
        assert!(contenedor_de_cgroup("/system.slice/docker-abc.scope").is_none());
    }

    #[test]
    fn show_de_systemd() {
        let t = "Id=crewdeck.service\nMainPID=812\nControlPID=0\nInvocationID=abc\nNRestarts=0\nActiveState=active\n\nId=crewdeck-respaldo-1.service\nMainPID=0\nControlPID=0\nInvocationID=\nNRestarts=0\nActiveState=inactive\n";
        let m = leer_show(t);
        assert_eq!(m["crewdeck.service"].main, 812);
        assert!(m["crewdeck.service"].activa);
        assert!(!m["crewdeck-respaldo-1.service"].activa);
    }

    #[test]
    fn huerfano_no_es_crewdeck() {
        // Este proceso de prueba no desciende de ningún ayudante ni de una raíz verificada: no pasa aunque su uid o su
        // cgroup tuvieran el nombre bueno (aquí, ni systemd lo conoce como MainPID).
        let yo = std::process::id() as i32;
        assert!(!de_crewdeck(yo, -5));
        assert!(de_crewdeck(yo, yo));
        // El padre de este proceso: se sube por la cadena y se encuentra.
        let padre = stat_de(yo).unwrap().0;
        if padre > 1 {
            assert!(de_crewdeck(yo, padre));
        }
    }

    #[test]
    fn subir_corta_si_el_padre_es_mas_nuevo() {
        let yo = std::process::id() as i32;
        let mut vistos = vec![];
        subir::<()>(yo, |c, _| {
            vistos.push(c);
            None
        });
        assert_eq!(vistos.first(), Some(&yo));
        // Cada uno nació antes que el anterior.
        let inicios: Vec<u64> = vistos.iter().filter_map(|p| stat_de(*p).map(|s| s.1)).collect();
        assert!(inicios.windows(2).all(|w| w[1] <= w[0]));
    }

    #[test]
    fn finales_del_nucleo() {
        assert!(motivo_fin("watchdog", "killed", "ABRT").unwrap().contains("SIGSTOP"));
        assert!(motivo_fin("core-dump", "dumped", "SEGV").unwrap().contains("SEGV"));
        assert!(motivo_fin("signal", "killed", "KILL").is_some());
        assert!(motivo_fin("success", "exited", "0").is_none());
        assert!(motivo_fin("exit-code", "exited", "75").is_none());
    }
}
