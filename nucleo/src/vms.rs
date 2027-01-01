//! Máquinas virtuales (Plan de la fase 6, V1): requisitos, lista, encender, apagar, forzar, pausar, seguir,
//! reiniciar y arranque automático. Las lleva libvirt; aquí no se duplica nada de lo que él ya sabe.
//!
//! Solo el ayudante (root) habla con libvirt, con `virsh`: el usuario `crewdeck` no entra en el grupo `libvirt`,
//! que equivale a root. Del núcleo solo acepta un UUID y una acción de la lista; nunca XML, rutas ni órdenes.
//! Las máquinas que no creó Crewdeck (sin su marca en los metadatos) se ven, pero no se tocan.

use crate::api::{admin, error, Estado, R};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::Event;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path as Ruta;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

/// Espacio de nombres de la marca de Crewdeck en los metadatos de cada máquina: `<vm sistema="linux"/>`.
pub(crate) const MARCA: &str = "urn:crewdeck:vm";
pub(crate) const IMAGENES: &str = "/var/lib/libvirt/images";
pub(crate) const GB: u64 = 1 << 30;

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS vm_permisos (
           agente INTEGER NOT NULL REFERENCES agentes(id) ON DELETE CASCADE, vm TEXT NOT NULL,
           nivel TEXT NOT NULL DEFAULT 'prohibido', PRIMARY KEY (agente, vm));
         CREATE TABLE IF NOT EXISTS vm_marcas (vm TEXT PRIMARY KEY, de_pruebas INTEGER NOT NULL DEFAULT 0, sistema TEXT);",
    )
}

/// UUID en minúsculas, como los escribe libvirt. Es lo único que llega a `virsh` desde fuera.
pub(crate) fn uuid_valido(u: &str) -> bool {
    u.len() == 36 && u.bytes().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == b'-' } else { c.is_ascii_digit() || (b'a'..=b'f').contains(&c) })
}

// ---------- Lado root (ayudante) ----------

fn hay(prog: &str) -> bool {
    ["/usr/bin/", "/usr/sbin/"].iter().any(|d| Ruta::new(&format!("{d}{prog}")).exists())
}

pub(crate) fn virsh(args: &[&str]) -> Result<String, String> {
    let mut v = vec!["-q", "-c", "qemu:///system"];
    v.extend(args);
    crate::ayudante::orden("virsh", &v, None)
}

/// Varias consultas en un solo proceso (conectar cuesta más que preguntar). Solo con órdenes fijas y UUID ya
/// validados. Una que falla deja su trozo vacío; las demás siguen.
fn consultar(ordenes: &[String]) -> Result<Vec<String>, String> {
    // Se separa por el texto, no por líneas: con «-q», el «echo» de virsh puede no acabar en salto de línea.
    const CORTE: &str = "@@crewdeck@@";
    let juntas = ordenes.iter().map(|o| format!("{o}; echo {CORTE}; ")).collect::<String>() + "echo fin";
    let s = virsh(&[&juntas])?;
    let mut partes: Vec<String> = s.split(CORTE).map(String::from).collect();
    // El último trozo es el «fin».
    partes.pop();
    if partes.len() != ordenes.len() {
        return Err("virsh falló: respuesta incompleta".into());
    }
    Ok(partes)
}

pub(crate) fn motor() -> bool {
    hay("virsh") && hay("qemu-system-x86_64") && ["libvirt-sock", "virtqemud-sock"].iter().any(|s| Ruta::new(&format!("/run/libvirt/{s}")).exists())
}

/// Solo para pruebas: deja usar la emulación por software, que es muy lenta.
pub(crate) fn sin_kvm() -> bool {
    std::env::var("CREWDECK_VM_SIN_KVM").is_ok_and(|v| v == "1")
}

fn analizar_requisitos(cpuinfo: &str, kvm: bool, motor: bool, sin_kvm: bool) -> Value {
    let linea = |k: &str| cpuinfo.lines().find(|l| l.split(':').next().is_some_and(|n| n.trim() == k)).and_then(|l| l.split_once(':')).map(|x| x.1.trim()).unwrap_or("");
    let tiene = |f: &str| linea("flags").split_whitespace().any(|x| x == f);
    let virt = kvm || tiene("vmx") || tiene("svm");
    let amd = linea("vendor_id") == "AuthenticAMD";
    let mut v = json!({ "listo": motor && (kvm || sin_kvm), "virtualizacion": virt, "kvm": kvm, "motor": motor });
    if !motor {
        v["instalar"] = json!("sudo crewdeck instalar-vms");
    }
    if !virt {
        v["ayuda"] = json!(if tiene("hypervisor") {
            "Este servidor es a su vez una máquina virtual, y su anfitrión no le deja crear otras. Activa ahí la virtualización anidada."
        } else if amd {
            "El procesador no la ofrece. Casi siempre está apagada: entra en la BIOS del equipo y activa «SVM» (a veces «AMD-V»)."
        } else {
            "El procesador no la ofrece. Casi siempre está apagada: entra en la BIOS del equipo y activa «Intel VT-x» (a veces «Intel Virtualization Technology»)."
        });
    } else if !kvm {
        v["ayuda"] = json!(if amd {
            "El procesador la tiene, pero el sistema no puede usarla: revisa que «SVM» esté activado en la BIOS y reinicia el servidor."
        } else {
            "El procesador la tiene, pero el sistema no puede usarla: revisa que «Intel VT-x» esté activado en la BIOS y reinicia el servidor."
        });
    }
    v
}

pub(crate) fn requisitos() -> Value {
    analizar_requisitos(&std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default(), Ruta::new("/dev/kvm").exists(), motor(), sin_kvm())
}

pub(crate) fn memoria(meminfo: &str, clave: &str) -> u64 {
    meminfo.lines().find_map(|l| l.strip_prefix(clave)?.strip_prefix(':')?.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0) * 1024
}

pub(crate) fn ram_libre() -> u64 {
    memoria(&std::fs::read_to_string("/proc/meminfo").unwrap_or_default(), "MemAvailable")
}

fn equipo() -> Value {
    let dir = if Ruta::new(IMAGENES).exists() { IMAGENES } else { "/var" };
    let disco = crate::ayudante::orden("df", &["-B1", "--output=avail", dir], None).ok().and_then(|s| s.lines().last()?.trim().parse::<u64>().ok()).unwrap_or(0);
    let mem = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    json!({ "nucleos": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1), "ram": memoria(&mem, "MemTotal"), "ram_libre": memoria(&mem, "MemAvailable"), "disco_libre": disco })
}

/// UUID → estado, con una sola conexión.
pub(crate) fn estados() -> Result<Vec<(String, &'static str)>, String> {
    let p = consultar(&["list --all --uuid", "list --uuid --state-running", "list --uuid --state-paused", "list --all --uuid --state-shutoff"].map(String::from))?;
    Ok(juntar_estados(&p[0], &p[1], &p[2], &p[3]))
}

fn juntar_estados(todas: &str, encendidas: &str, pausadas: &str, apagadas: &str) -> Vec<(String, &'static str)> {
    let esta = |l: &str, u: &str| l.lines().any(|x| x.trim() == u);
    todas
        .lines()
        .map(str::trim)
        .filter(|u| uuid_valido(u))
        .map(|u| (u.to_string(), if esta(encendidas, u) { "encendida" } else if esta(pausadas, u) { "pausada" } else if esta(apagadas, u) { "apagada" } else { "error" }))
        .collect()
}

pub(crate) fn campo<'a>(info: &'a str, clave: &str) -> &'a str {
    info.lines().find_map(|l| l.strip_prefix(clave)?.strip_prefix(':')).map(str::trim).unwrap_or("")
}

/// El sistema que guarda la marca; `None` si la máquina no es de Crewdeck.
pub(crate) fn leer_marca(metadatos: &str) -> Option<&'static str> {
    let m = metadatos.trim();
    if !m.starts_with('<') {
        return None;
    }
    Some(["linux", "windows"].into_iter().find(|s| m.contains(&format!("sistema=\"{s}\"")) || m.contains(&format!("sistema='{s}'"))).unwrap_or("otro"))
}

fn segundos(ruta: &str) -> Option<u64> {
    std::fs::metadata(ruta).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs())
}

/// Desde cuándo está así, por los archivos que deja libvirt: el PID al encender, el estado al pausar y el registro al apagar.
fn desde(nombre: &str, estado: &str) -> Option<u64> {
    if nombre.is_empty() || nombre.contains('/') || nombre.starts_with('.') {
        return None;
    }
    match estado {
        "encendida" => segundos(&format!("/run/libvirt/qemu/{nombre}.pid")),
        "pausada" => segundos(&format!("/run/libvirt/qemu/{nombre}.xml")),
        _ => segundos(&format!("/var/log/libvirt/qemu/{nombre}.log")),
    }
}

const CONSULTAS: usize = 6;

fn consultas(u: &str, encendida: bool) -> [String; CONSULTAS] {
    [
        format!("dominfo {u}"),
        format!("metadata {u} --uri {MARCA}"),
        format!("domblklist {u} --details"),
        format!("domblkinfo {u} --all"),
        format!("domiflist {u}"),
        // Con «--source arp» también salen las de la red de casa, si el servidor ya habló con ellas.
        if encendida { format!("domifaddr {u} --source lease; domifaddr {u} --source arp") } else { "echo".into() },
    ]
}

fn armar(u: &str, estado: &str, p: &[String], instantaneas: usize) -> Value {
    let info = &p[0];
    let marca = leer_marca(&p[1]);
    let tam = |d: &str| -> (u64, u64) {
        p[3].lines()
            .find_map(|l| {
                let c: Vec<&str> = l.split_whitespace().collect();
                (c.len() >= 3 && c[0] == d).then(|| (c[1].parse().unwrap_or(0), c[2].parse().unwrap_or(0)))
            })
            .unwrap_or((0, 0))
    };
    // Tipo, dispositivo, destino y origen; los CD no cuentan.
    let discos: Vec<Value> = p[2]
        .lines()
        .filter_map(|l| {
            let c: Vec<&str> = l.split_whitespace().collect();
            (c.len() >= 3 && c[1] == "disk").then(|| c[2])
        })
        .enumerate()
        .map(|(i, d)| {
            let (t, o) = tam(d);
            json!({ "nombre": if i == 0 { "principal" } else { d }, "tamano": t, "ocupa": o })
        })
        .collect();
    let casa = p[4].lines().any(|l| matches!(l.split_whitespace().nth(1), Some("direct" | "bridge")));
    let ip = p[5].lines().find_map(|l| {
        let c: Vec<&str> = l.split_whitespace().collect();
        let i = c.iter().position(|x| *x == "ipv4")?;
        c.get(i + 1)?.split('/').next()?.parse::<std::net::Ipv4Addr>().ok().map(|x| x.to_string())
    });
    let nombre = campo(info, "Name");
    json!({
        "id": u, "nombre": nombre, "sistema": marca.unwrap_or("otro"), "estado": estado, "desde": desde(nombre, estado),
        "cpu": campo(info, "CPU(s)").parse::<u32>().unwrap_or(0),
        "ram": campo(info, "Max memory").split_whitespace().next().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0) * 1024,
        "discos": discos, "ip": ip, "red": if casa { "casa" } else { "nat" },
        "al_arrancar": campo(info, "Autostart").starts_with("enable"), "instantaneas": instantaneas, "de_fuera": marca.is_none(),
    })
}

fn lista() -> Result<Value, String> {
    let est = estados()?;
    let mut ordenes = Vec::new();
    for (u, e) in &est {
        ordenes.extend(consultas(u, *e == "encendida"));
        ordenes.push(format!("snapshot-list {u} --name"));
    }
    if ordenes.is_empty() {
        return Ok(json!([]));
    }
    let p = consultar(&ordenes)?;
    Ok(est
        .iter()
        .zip(p.chunks(CONSULTAS + 1))
        // Sin nombre es que la borraron entre una pregunta y la otra.
        .filter(|(_, p)| !campo(&p[0], "Name").is_empty())
        .map(|((u, e), p)| armar(u, e, p, p[CONSULTAS].lines().filter(|l| !l.trim().is_empty()).count()))
        .collect())
}

/// Desde qué estados vale cada acción y con qué orden de `virsh` se hace.
fn accion_virsh(accion: &str) -> Option<(&'static [&'static str], &'static str)> {
    Some(match accion {
        "encender" => (&["apagada", "error"], "start"),
        "apagar" => (&["encendida"], "shutdown"),
        "forzar" => (&["encendida", "pausada", "error"], "destroy"),
        "pausar" => (&["encendida"], "suspend"),
        "seguir" => (&["pausada"], "resume"),
        "reiniciar" => (&["encendida"], "reboot"),
        _ => return None,
    })
}

/// La máquina tiene que existir y llevar la marca de Crewdeck: se comprueba aquí, no se le cree al núcleo.
pub(crate) fn propia(a: &Value) -> Result<(String, &'static str), String> {
    let u = a["id"].as_str().unwrap_or("");
    if !uuid_valido(u) {
        return Err("Identificador de máquina no válido".into());
    }
    let e = estados()?.into_iter().find(|x| x.0 == u).ok_or("Esa máquina no existe")?;
    if virsh(&["metadata", u, "--uri", MARCA]).ok().and_then(|m| leer_marca(&m)).is_none() {
        return Err("Esta máquina se creó fuera de Crewdeck: aquí solo se mira".into());
    }
    Ok(e)
}

pub fn atender_root(accion: &str, a: &Value) -> Result<Value, String> {
    if accion == "vm_requisitos" {
        return Ok(requisitos());
    }
    if accion == "vm_instalar" {
        return instalar();
    }
    if accion == "vm_lista" {
        let r = requisitos();
        let vms = if r["motor"] == true { lista()? } else { json!([]) };
        return Ok(json!({ "requisitos": r, "equipo": equipo(), "vms": vms }));
    }
    if !motor() {
        return Err("Falta el motor de máquinas virtuales: instálalo con «sudo crewdeck instalar-vms»".into());
    }
    if accion == "vm_estados" {
        return Ok(Value::Object(estados()?.into_iter().map(|(u, e)| (u, json!(e))).collect()));
    }
    if accion == "vm_arranque" {
        let activo = a["activo"].as_bool().ok_or("Falta «activo»")?;
        let (u, _) = propia(a)?;
        if activo { virsh(&["autostart", &u])? } else { virsh(&["autostart", "--disable", &u])? };
        return Ok(json!({ "ok": true }));
    }
    if let Some(r) = crate::vms_importar::atender_root(accion, a) {
        return r;
    }
    if let Some(r) = crate::vms_crear::atender_root(accion, a) {
        return r;
    }
    if let Some(r) = crate::vms_instantaneas::atender_root(accion, a) {
        return r;
    }
    if let Some(r) = crate::vms_agentes::atender_root(accion, a) {
        return r;
    }
    let (vale, orden) = accion.strip_prefix("vm_").and_then(accion_virsh).ok_or("Acción desconocida")?;
    let (u, estado) = propia(a)?;
    if !vale.contains(&estado) {
        return Err(format!("No se puede: la máquina está {}", if estado == "error" { "con un error" } else { estado }));
    }
    if orden == "start" {
        let r = requisitos();
        if r["listo"] != true {
            return Err(r["ayuda"].as_str().unwrap_or("Este servidor no está listo para máquinas virtuales").into());
        }
        let ram = campo(&virsh(&["dominfo", &u])?, "Max memory").split_whitespace().next().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0) * 1024;
        let libre = ram_libre();
        if ram + GB > libre {
            return Err(format!("No hay RAM libre para encenderla: pide {:.1} GB, quedan {:.1} GB y el servidor necesita 1 GB", ram as f64 / GB as f64, libre as f64 / GB as f64));
        }
        // La red de las máquinas puede estar parada (otra la apagó, o no arrancó con el servidor).
        if virsh(&["net-info", "default"]).is_ok_and(|i| campo(&i, "Active") == "no") {
            let _ = virsh(&["net-start", "default"]);
        }
    }
    virsh(&[orden, &u])?;
    Ok(json!({ "ok": true }))
}

/// Pantalla (V3): abre el socket VNC de una máquina propia y encendida. La ruta del socket la da libvirt (`<graphics
/// type='vnc' socket='…'>` del XML en marcha); se exige que esté bajo sus carpetas y sin `..`. Nada escucha en la red.
pub fn pantalla_root(a: &Value) -> Result<std::os::unix::net::UnixStream, String> {
    if !motor() {
        return Err("Falta el motor de máquinas virtuales".into());
    }
    let (u, e) = propia(a)?;
    if e != "encendida" && e != "pausada" {
        return Err("Enciéndela para ver su pantalla".into());
    }
    let ruta = socket_vnc(&virsh(&["dumpxml", &u])?).ok_or("Esta máquina no tiene pantalla por socket (se creó antes o fuera de Crewdeck)")?;
    std::os::unix::net::UnixStream::connect(&ruta).map_err(|x| format!("No se pudo abrir la pantalla: {x}"))
}

/// La ruta del socket VNC del XML en marcha, solo si está en las carpetas de libvirt.
pub(crate) fn socket_vnc(xml: &str) -> Option<String> {
    let g = xml.split("<graphics").skip(1).find(|g| g.trim_start().starts_with("type='vnc'") || g.trim_start().starts_with("type=\"vnc\""))?;
    let g = &g[..g.find('>')?];
    let i = g.find("socket=")? + 7;
    let q = g[i..].chars().next()?;
    let r = &g[i + 1..];
    let r = &r[..r.find(q)?];
    let bien = ["/var/lib/libvirt/qemu/", "/run/libvirt/qemu/"].iter().any(|p| r.starts_with(p)) && !r.contains("..") && r.ends_with(".sock");
    bien.then(|| r.to_string())
}

/// Primer 192.168.N.0/24 que no usa ninguna ruta del servidor.
fn subred_libre(rutas: &str) -> Option<u8> {
    (122..=200).find(|n| !rutas.contains(&format!("192.168.{n}.")))
}

/// Red por defecto (NAT). Si su subred ya la usa el servidor (por ejemplo, porque él mismo es una VM), se cambia por una libre.
fn preparar_red() -> Result<(), String> {
    let info = match virsh(&["net-info", "default"]) {
        Ok(i) => i,
        Err(_) => {
            virsh(&["net-define", "/usr/share/libvirt/networks/default.xml"])?;
            virsh(&["net-info", "default"])?
        }
    };
    if campo(&info, "Active") != "yes" && virsh(&["net-start", "default"]).is_err() {
        let n = subred_libre(&crate::ayudante::orden("ip", &["-4", "route"], None)?).ok_or("No queda ninguna subred 192.168.x.0 libre para las máquinas")?;
        let xml = virsh(&["net-dumpxml", "--inactive", "default"])?.replace("192.168.122.", &format!("192.168.{n}."));
        crate::ayudante::orden("virsh", &["-q", "-c", "qemu:///system", "net-define", "/dev/stdin"], Some(&xml))?;
        virsh(&["net-start", "default"]).map_err(|m| format!("No se pudo encender la red de las máquinas: {m}"))?;
    }
    virsh(&["net-autostart", "default"]).map(|_| ())
}

/// Solo desde `sudo crewdeck instalar-vms`: el ayudante no tiene red.
fn instalar() -> Result<Value, String> {
    let apt = |args: &[&str]| {
        let mut v = vec!["DEBIAN_FRONTEND=noninteractive", "apt-get", "-y", "-q"];
        v.extend(args);
        crate::ayudante::orden("env", &v, None)
    };
    apt(&["update"]).map_err(|m| format!("No se pudo leer la lista de paquetes: {m}"))?;
    apt(&["install", "--no-install-recommends", "qemu-system-x86", "qemu-utils", "libvirt-daemon-system", "libvirt-clients", "dnsmasq-base", "ovmf", "swtpm", "swtpm-tools"])
        .map_err(|m| format!("No se pudo instalar QEMU y libvirt: {m}"))?;
    if virsh(&["version"]).is_err() {
        let _ = crate::ayudante::orden("systemctl", &["enable", "--now", "libvirtd"], None);
        virsh(&["version"]).map_err(|m| format!("libvirt no responde: {m}"))?;
    }
    for d in ["discos", "iso", "plantillas"] {
        std::fs::create_dir_all(format!("{IMAGENES}/crewdeck/{d}")).map_err(|e| e.to_string())?;
    }
    preparar_red()?;
    Ok(requisitos())
}

// ---------- Lado del panel ----------

/// Tras «apagar», libvirt sigue diciendo «encendida» hasta que el sistema se cierra: se enseña «apagando» este tiempo.
const ESPERA_APAGADO: Duration = Duration::from_secs(300);

#[derive(Default)]
struct Memoria {
    /// Último estado conocido de cada máquina; `None` hasta la primera consulta.
    vistos: Option<HashMap<String, String>>,
    apagando: HashMap<String, Instant>,
}

impl Memoria {
    /// El estado que se enseña, sabiendo si se le pidió apagarse.
    fn visible(&mut self, id: &str, real: &str) -> String {
        if real != "encendida" {
            self.apagando.remove(id);
        } else if self.apagando.get(id).is_some_and(|t| t.elapsed() < ESPERA_APAGADO) {
            return "apagando".into();
        }
        real.into()
    }

    /// Apunta los estados nuevos y devuelve los que cambiaron (la primera vez, ninguno).
    fn poner(&mut self, reales: &serde_json::Map<String, Value>) -> Vec<(String, String)> {
        let nuevos: HashMap<String, String> = reales.iter().map(|(u, e)| (u.clone(), self.visible(u, e.as_str().unwrap_or("error")))).collect();
        self.apagando.retain(|u, _| nuevos.contains_key(u));
        let Some(antes) = self.vistos.replace(nuevos.clone()) else { return vec![] };
        let mut c: Vec<(String, String)> = nuevos.into_iter().filter(|(u, e)| antes.get(u) != Some(e)).collect();
        c.extend(antes.into_keys().filter(|u| !reales.contains_key(u)).map(|u| (u, "borrada".into())));
        c
    }
}

fn memoria_vms<X>(f: impl FnOnce(&mut Memoria) -> X) -> X {
    static M: Mutex<Option<Memoria>> = Mutex::new(None);
    f(M.lock().unwrap_or_else(|x| x.into_inner()).get_or_insert_with(Memoria::default))
}

fn canal() -> &'static broadcast::Sender<(String, String)> {
    static C: OnceLock<broadcast::Sender<(String, String)>> = OnceLock::new();
    C.get_or_init(|| broadcast::channel(64).0)
}

/// Despierta al vigilante tras una orden.
pub(crate) fn despertador() -> &'static tokio::sync::Notify {
    static N: OnceLock<tokio::sync::Notify> = OnceLock::new();
    N.get_or_init(tokio::sync::Notify::new)
}

/// Cambios de estado como eventos «vm» del canal único. Solo para administradores.
pub(crate) fn flujo(u: &crate::datos::Usuario) -> impl tokio_stream::Stream<Item = Result<Event, std::convert::Infallible>> + Send + 'static {
    use tokio_stream::StreamExt;
    // Quien no los ve tampoco cuenta como oyente (su canal nace cerrado): sin administradores conectados no se consulta a libvirt.
    let rx = if u.rol == "administrador" { canal().subscribe() } else { broadcast::channel(1).1 };
    tokio_stream::wrappers::BroadcastStream::new(rx).filter_map(|x| x.ok().map(|(id, estado)| Ok(Event::default().event("vm").data(json!({ "id": id, "estado": estado }).to_string()))))
}

/// Consulta los estados y avisa de los que cambiaron. De una en una, para que una respuesta vieja no pise a otra nueva.
async fn revisar() -> Result<(), String> {
    static UNA: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _g = UNA.lock().await;
    let v = crate::ayudante::pedir("vm_estados", json!({}), Duration::from_secs(20)).await?;
    let cambios = v.as_object().map(|o| memoria_vms(|m| m.poner(o))).unwrap_or_default();
    for c in cambios {
        let _ = canal().send(c);
    }
    Ok(())
}

pub fn al_arrancar() {
    tokio::spawn(async move {
        let mut ultima_orden: Option<Instant> = None;
        loop {
            let reciente = ultima_orden.is_some_and(|t| t.elapsed() < Duration::from_secs(60));
            let mut pausa = if reciente || memoria_vms(|m| !m.apagando.is_empty()) { 2 } else { 10 };
            if canal().receiver_count() > 0 && revisar().await.is_err() {
                pausa = 60; // sin motor instalado, o sin ayudante
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(pausa)) => {}
                _ = despertador().notified() => ultima_orden = Some(Instant::now()),
            }
        }
    });
}

pub(crate) async fn pedir(accion: &str, args: Value, segundos: u64) -> R<Value> {
    crate::ayudante::pedir(accion, args, Duration::from_secs(segundos)).await.map_err(|m| error(codigo(&m), &m))
}

pub(crate) fn codigo(m: &str) -> StatusCode {
    if m.contains("ayudante del sistema no está en marcha") {
        StatusCode::SERVICE_UNAVAILABLE
    } else if m.starts_with("Esa máquina no existe") || m.starts_with("Esa instantánea no existe") || m.starts_with("Esa plantilla no existe") {
        StatusCode::NOT_FOUND
    } else if m.contains(" falló: ") || m.contains("ayudante") {
        StatusCode::BAD_GATEWAY
    } else if m.starts_with("Identificador") || m.starts_with("Falta «") {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::CONFLICT
    }
}

pub async fn ver(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let mut v = pedir("vm_lista", json!({}), 60).await?;
    let mut agentes: HashMap<String, Vec<String>> = HashMap::new();
    {
        let c = e.0.datos.c();
        let filas = c
            .prepare("SELECT p.vm, a.nombre FROM vm_permisos p JOIN agentes a ON a.id=p.agente WHERE p.nivel<>'prohibido' ORDER BY a.nombre")
            .and_then(|mut s| s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>())
            .unwrap_or_default();
        for (vm, a) in filas {
            agentes.entry(vm).or_default().push(a);
        }
    }
    if let Some(l) = v["vms"].as_array_mut() {
        for x in l.iter_mut() {
            let id = x["id"].as_str().unwrap_or("").to_string();
            let real = x["estado"].as_str().unwrap_or("error").to_string();
            x["estado"] = json!(memoria_vms(|m| m.visible(&id, &real)));
            x["agentes"] = json!(agentes.remove(&id).unwrap_or_default());
        }
        l.sort_by_key(|x| x["nombre"].as_str().unwrap_or("").to_lowercase());
    }
    Ok(Json(v))
}

/// «Apagando» en el panel tras un «apagar» que no vino de él (V5: lo pide un agente).
pub(crate) fn marcar_apagando(id: &str) {
    memoria_vms(|m| m.apagando.insert(id.to_string(), Instant::now()));
}

pub async fn accion(State(e): State<Estado>, h: HeaderMap, Path((id, accion)): Path<(String, String)>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    if accion_virsh(&accion).is_none() || !uuid_valido(&id) {
        return Err(error(StatusCode::NOT_FOUND, "Esa máquina no existe"));
    }
    if accion != "forzar" && memoria_vms(|m| m.apagando.get(&id).is_some_and(|t| t.elapsed() < ESPERA_APAGADO) && m.vistos.as_ref().and_then(|v| v.get(&id)).is_some_and(|x| x == "apagando")) {
        return Err(error(StatusCode::CONFLICT, "No se puede: la máquina se está apagando"));
    }
    pedir(&format!("vm_{accion}"), json!({ "id": id }), 90).await?;
    if accion == "apagar" {
        memoria_vms(|m| m.apagando.insert(id.clone(), Instant::now()));
    }
    let _ = revisar().await;
    despertador().notify_one();
    crate::bitacora::anotar(&e, "sistema", &format!("{} dio la orden «{accion}» a una máquina virtual", yo.usuario), json!({ "ruta": "vms", "vm": id }));
    Ok((StatusCode::ACCEPTED, Json(json!({ "ok": true }))))
}

#[derive(Deserialize)]
pub struct Arranque {
    activo: bool,
}

pub async fn arranque(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>, Json(p): Json<Arranque>) -> R<Json<Value>> {
    admin(&e, &h)?;
    pedir("vm_arranque", json!({ "id": id, "activo": p.activo }), 30).await.map(Json)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    const U: &str = "0c6f1f2a-7d1b-4c55-9a01-000000000001";

    #[test]
    fn uuid() {
        assert!(uuid_valido(U));
        for m in ["", "default", "0c6f1f2a-7d1b-4c55-9a01-00000000000", "0C6F1F2A-7D1B-4C55-9A01-000000000001", "0c6f1f2a-7d1b-4c55-9a01-0000000000;1", "--all-7d1b-4c55-9a01-000000000000000", "0c6f1f2a_7d1b-4c55-9a01-000000000001"] {
            assert!(!uuid_valido(m), "{m}");
        }
        let sal = atender_root("vm_borrar_todo", &json!({ "id": U }));
        assert!(sal.is_err());
    }

    #[test]
    fn que_falta() {
        let intel = "processor\t: 0\nvendor_id\t: GenuineIntel\nflags\t\t: fpu vme vmx sse\n";
        let v = analizar_requisitos(intel, true, true, false);
        assert!(v["listo"] == true && v["ayuda"].is_null() && v["instalar"].is_null());
        let v = analizar_requisitos(intel, true, false, false);
        assert!(v["listo"] == false && v["virtualizacion"] == true && v["instalar"] == "sudo crewdeck instalar-vms");
        // El procesador la tiene, pero no hay /dev/kvm.
        let v = analizar_requisitos(intel, false, true, false);
        assert!(v["listo"] == false && v["kvm"] == false && v["ayuda"].as_str().unwrap().contains("VT-x"));
        let v = analizar_requisitos("vendor_id : AuthenticAMD\nflags : fpu sse\n", false, true, false);
        assert!(v["virtualizacion"] == false && v["ayuda"].as_str().unwrap().contains("SVM"));
        let v = analizar_requisitos("vendor_id : GenuineIntel\nflags : fpu hypervisor\n", false, true, true);
        assert!(v["listo"] == true && v["ayuda"].as_str().unwrap().contains("anidada"));
    }

    #[test]
    fn lee_a_virsh() {
        let p: Vec<String> = [
            "Id:             3\nName:           Home Assistant\nUUID:           x\nState:          running\nCPU(s):         2\nCPU time:       12.3s\nMax memory:     2097152 KiB\nUsed memory:    2097152 KiB\nPersistent:     yes\nAutostart:      enable\n",
            "<vm sistema=\"linux\"/>\n",
            " Type   Device   Target   Source\n---------------------------------\n file   disk     vda      /var/lib/libvirt/images/crewdeck/discos/a b.qcow2\n file   cdrom    sda      -\n file   disk     vdb      /x.qcow2\n",
            " Target   Capacity      Allocation   Physical\n-----------------------------------------\n vda      21474836480   3650722201   21478375424\n sda      -             -            -\n vdb      1024          512          1024\n",
            " Interface   Type     Source   Model    MAC\n-------------------------------------------------------\n vnet0       direct   eno1     virtio   52:54:00:11:22:33\n",
            " Name       MAC address          Protocol     Address\n-------------------------------------------------------------------------------\n vnet0      52:54:00:11:22:33    ipv4         192.168.122.77/24\n",
        ]
        .map(String::from)
        .to_vec();
        let v = armar(U, "encendida", &p, 2);
        assert_eq!(v["nombre"], "Home Assistant");
        assert!(v["cpu"] == 2 && v["ram"] == 2u64 << 30 && v["al_arrancar"] == true && v["instantaneas"] == 2 && v["de_fuera"] == false);
        assert_eq!(v["discos"], json!([{ "nombre": "principal", "tamano": 21474836480u64, "ocupa": 3650722201u64 }, { "nombre": "vdb", "tamano": 1024, "ocupa": 512 }]));
        assert!(v["ip"] == "192.168.122.77" && v["red"] == "casa" && v["sistema"] == "linux");
        // Sin marca, sin red y sin datos de disco: se ve, pero es de fuera.
        let mut q = vec![String::new(); CONSULTAS];
        q[0] = "Name:           vieja\nCPU(s):         1\nMax memory:     1024 KiB\nAutostart:      disable\n".into();
        let v = armar(U, "apagada", &q, 0);
        assert!(v["de_fuera"] == true && v["ip"].is_null() && v["red"] == "nat" && v["al_arrancar"] == false && v["discos"] == json!([]));
    }

    #[test]
    fn marca_y_estados() {
        assert_eq!(leer_marca("<vm sistema='windows'/>"), Some("windows"));
        assert_eq!(leer_marca("<vm sistema=\"raro\"/>"), Some("otro"));
        assert_eq!(leer_marca("\n"), None);
        assert_eq!(leer_marca("error: metadata not found"), None);
        let (a, b, c) = (U, "0c6f1f2a-7d1b-4c55-9a01-000000000002", "0c6f1f2a-7d1b-4c55-9a01-000000000003");
        let v = juntar_estados(&format!("{a}\n{b}\n\n{c}\n"), &format!("{a}\n"), "\n", &format!("{b}\n"));
        assert_eq!(v, vec![(a.to_string(), "encendida"), (b.to_string(), "apagada"), (c.to_string(), "error")]);
        assert_eq!(subred_libre("default via 192.168.122.1 dev enp1s0\n192.168.123.0/24 dev x\n"), Some(124));
    }

    #[test]
    fn cambios_de_estado() {
        let mapa = |e: &[(&str, &str)]| e.iter().map(|(u, x)| (u.to_string(), json!(x))).collect::<serde_json::Map<_, _>>();
        let mut m = Memoria::default();
        assert!(m.poner(&mapa(&[("a", "encendida"), ("b", "apagada")])).is_empty());
        assert!(m.poner(&mapa(&[("a", "encendida"), ("b", "apagada")])).is_empty());
        m.apagando.insert("a".into(), Instant::now());
        assert_eq!(m.poner(&mapa(&[("a", "encendida"), ("b", "apagada")])), vec![("a".into(), "apagando".into())]);
        assert_eq!(m.poner(&mapa(&[("a", "apagada"), ("b", "apagada")])), vec![("a".into(), "apagada".into())]);
        // Al volver a encenderla ya no cuenta la orden de antes.
        assert_eq!(m.poner(&mapa(&[("a", "encendida"), ("b", "apagada")])), vec![("a".into(), "encendida".into())]);
        assert_eq!(m.poner(&mapa(&[("a", "encendida")])), vec![("b".into(), "borrada".into())]);
    }

    #[test]
    fn socket_de_la_pantalla() {
        let x = "<domain><devices><graphics type='vnc' socket='/var/lib/libvirt/qemu/domain-3-prueba/vnc.sock'><listen type='socket' socket='/var/lib/libvirt/qemu/domain-3-prueba/vnc.sock'/></graphics></devices></domain>";
        assert_eq!(socket_vnc(x).as_deref(), Some("/var/lib/libvirt/qemu/domain-3-prueba/vnc.sock"));
        assert_eq!(socket_vnc("<graphics type='vnc' port='5900' autoport='yes'>"), None);
        assert_eq!(socket_vnc("<graphics type='vnc' socket='/tmp/x.sock'>"), None);
        assert_eq!(socket_vnc("<graphics type='vnc' socket='/var/lib/libvirt/qemu/../../../tmp/x.sock'>"), None);
        assert_eq!(socket_vnc("<graphics type='spice' socket='/var/lib/libvirt/qemu/a.sock'>"), None);
    }

    #[test]
    fn codigos() {
        assert_eq!(codigo("El ayudante del sistema no está en marcha"), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(codigo("Esa máquina no existe"), StatusCode::NOT_FOUND);
        assert_eq!(codigo("virsh falló: error: x"), StatusCode::BAD_GATEWAY);
        assert_eq!(codigo("No se puede: la máquina está apagada"), StatusCode::CONFLICT);
        assert_eq!(codigo("Identificador de máquina no válido"), StatusCode::BAD_REQUEST);
    }
}
