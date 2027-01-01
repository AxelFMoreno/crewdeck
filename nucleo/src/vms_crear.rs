//! Máquinas virtuales, V2 (Plan de la fase 6): crear, cambiar, agrandar el disco y borrar; imágenes ISO (subir,
//! descargar de una lista fija con su suma publicada, y borrar).
//!
//! Igual que en V1, solo el ayudante (root) habla con libvirt. **El XML lo escribe él**, a partir de valores que
//! vuelve a validar (nombre, sistema, CPU, RAM, disco, ISO por nombre): del núcleo nunca acepta XML ni rutas.
//! Los ISO subidos o descargados llegan a `<datos>/vms-entrada/` (del usuario crewdeck); el ayudante los pasa a
//! `images/crewdeck/iso` sin seguir enlaces, con un solo nombre en el disco, y comprueba que son de verdad un ISO.

use crate::api::{admin, error, Estado, R};
use crate::vms::{campo, estados, propia, uuid_valido, virsh, GB, IMAGENES, MARCA};
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::{Path as Ruta, PathBuf};
use std::sync::{Mutex, OnceLock};

/// `O_NOFOLLOW` de Linux (sin traer `libc` solo por esto): abrir un enlace simbólico falla.
#[cfg(any(target_arch = "aarch64", target_arch = "arm"))]
const O_NOFOLLOW: i32 = 0o100000;
#[cfg(not(any(target_arch = "aarch64", target_arch = "arm")))]
const O_NOFOLLOW: i32 = 0o400000;

fn dir_iso() -> String {
    format!("{IMAGENES}/crewdeck/iso")
}
fn dir_discos() -> String {
    format!("{IMAGENES}/crewdeck/discos")
}
pub(crate) fn dir_discos_raiz() -> String {
    dir_discos()
}
fn entrada(datos: &Ruta) -> PathBuf {
    datos.join("vms-entrada")
}
fn entrada_root() -> PathBuf {
    entrada(Ruta::new(&std::env::var("CREWDECK_DATOS").unwrap_or_else(|_| "/var/lib/crewdeck".into())))
}

// ---------- Validación (la usan los dos lados) ----------

/// Nombre de una máquina: 1–40; letras, números, espacio, `-_.`; sin espacios en los bordes ni `-` al principio.
pub(crate) fn nombre_valido(n: &str) -> bool {
    let c = n.chars().count();
    (1..=40).contains(&c) && n.trim() == n && !n.starts_with('-') && !n.starts_with('.') && n.chars().all(|x| x.is_alphanumeric() || " -_.".contains(x))
}

/// Nombre de un ISO: letras y números ASCII y `._+-`, acabado en `.iso`, hasta 120.
pub(crate) fn nombre_iso_valido(n: &str) -> bool {
    (5..=120).contains(&n.len())
        && !n.starts_with('.')
        && !n.starts_with('-')
        && n.to_ascii_lowercase().ends_with(".iso")
        && n.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

pub(crate) fn sistema_valido(s: &str) -> bool {
    matches!(s, "linux" | "windows" | "otro")
}

fn xml_esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\'', "&apos;").replace('"', "&quot;")
}

/// Los límites del equipo: (núcleos, RAM total en MB, disco libre en GB donde van los discos).
pub(crate) fn limites() -> (u32, u64, u64) {
    let nucleos = std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(1);
    let ram = crate::vms::memoria(&std::fs::read_to_string("/proc/meminfo").unwrap_or_default(), "MemTotal") / (1024 * 1024);
    let dir = if Ruta::new(&dir_discos()).exists() { dir_discos() } else { IMAGENES.to_string() };
    let libre = crate::ayudante::orden("df", &["-B1", "--output=avail", &dir], None).ok().and_then(|s| s.lines().last()?.trim().parse::<u64>().ok()).unwrap_or(0) / GB;
    (nucleos, ram, libre)
}

/// Comprueba CPU, RAM y disco contra el equipo. `disco_gb` = None si no se crea disco.
pub(crate) fn comprobar_recursos(cpu: u32, ram_mb: u64, disco_gb: Option<u64>, (nucleos, ram_total, disco_libre): (u32, u64, u64)) -> Result<(), String> {
    if cpu == 0 || cpu > nucleos {
        return Err(format!("CPU: entre 1 y {nucleos} (los núcleos del servidor)"));
    }
    if ram_mb < 256 || ram_mb.saturating_add(1024) > ram_total {
        return Err(format!("RAM: entre 256 MB y {} MB (al servidor le queda al menos 1 GB)", ram_total.saturating_sub(1024)));
    }
    if let Some(d) = disco_gb {
        if d == 0 || d.saturating_add(10) > disco_libre {
            return Err(format!("Disco: entre 1 GB y {} GB (deja 10 GB libres)", disco_libre.saturating_sub(10)));
        }
    }
    Ok(())
}

// ---------- Lado root (ayudante) ----------

/// La red de la máquina: `None` = «nat» (la red `default` de libvirt); `Some(dev)` = «casa», macvtap sobre esa interfaz.
pub(crate) fn xml_red(casa: Option<&str>, modelo: &str) -> String {
    match casa {
        Some(dev) => format!("<interface type='direct'><source dev='{}' mode='bridge'/><model type='{modelo}'/></interface>", xml_esc(dev)),
        None => format!("<interface type='network'><source network='default'/><model type='{modelo}'/></interface>"),
    }
}

/// El XML de una máquina nueva. Todo ya validado; aun así, cada texto va escapado.
/// Windows (V6): UEFI con arranque seguro y las claves de Microsoft, TPM 2.0 emulado, disco SATA y red e1000e (el
/// instalador los ve sin controladores) y, si está, el CD de virtio-win como segunda unidad para las herramientas.
#[allow(clippy::too_many_arguments)]
pub(crate) fn xml(nombre: &str, uuid: &str, sistema: &str, cpu: u32, ram_mb: u64, disco: &str, iso: Option<&str>, kvm: bool, casa: Option<&str>, controladores: Option<&str>) -> String {
    xml_con_arranque(nombre, uuid, sistema, cpu, ram_mb, disco, iso, kvm, casa, controladores, false)
}

/// Igual, y `uefi` para Linux u otros que arrancan con UEFI (discos importados): sin arranque seguro, que muchos
/// sistemas instalados en otra máquina no traen firmado. Windows siempre va con UEFI y arranque seguro.
#[allow(clippy::too_many_arguments)]
pub(crate) fn xml_con_arranque(nombre: &str, uuid: &str, sistema: &str, cpu: u32, ram_mb: u64, disco: &str, iso: Option<&str>, kvm: bool, casa: Option<&str>, controladores: Option<&str>, uefi: bool) -> String {
    let win = sistema == "windows";
    let cd = iso.map(|i| format!("<source file='{}'/>", xml_esc(i))).unwrap_or_default();
    let os = if win {
        "<os firmware='efi'><type arch='x86_64' machine='q35'>hvm</type><firmware><feature enabled='yes' name='secure-boot'/><feature enabled='yes' name='enrolled-keys'/></firmware><loader secure='yes'/><boot dev='hd'/><boot dev='cdrom'/></os>".to_string()
    } else if uefi {
        "<os firmware='efi'><type arch='x86_64' machine='q35'>hvm</type><firmware><feature enabled='no' name='secure-boot'/></firmware><boot dev='hd'/><boot dev='cdrom'/></os>".to_string()
    } else {
        "<os><type arch='x86_64' machine='q35'>hvm</type><boot dev='hd'/><boot dev='cdrom'/></os>".to_string()
    };
    let rasgos = if win {
        "<features><acpi/><apic/><smm state='on'/><hyperv mode='custom'><relaxed state='on'/><vapic state='on'/><spinlocks state='on' retries='8191'/><vpindex state='on'/><synic state='on'/><stimer state='on'/></hyperv></features>"
    } else {
        "<features><acpi/><apic/></features>"
    };
    let disco_xml = if win {
        format!("<disk type='file' device='disk'><driver name='qemu' type='qcow2' discard='unmap'/><source file='{}'/><target dev='sdc' bus='sata'/></disk>", xml_esc(disco))
    } else {
        format!("<disk type='file' device='disk'><driver name='qemu' type='qcow2' discard='unmap'/><source file='{}'/><target dev='vda' bus='virtio'/></disk>", xml_esc(disco))
    };
    let extra = if win {
        let c = controladores.map(|i| format!("<source file='{}'/>", xml_esc(i))).unwrap_or_default();
        format!("<disk type='file' device='cdrom'><driver name='qemu' type='raw'/>{c}<target dev='sdb' bus='sata'/><readonly/></disk>\n    <tpm model='tpm-crb'><backend type='emulator' version='2.0'/></tpm>")
    } else {
        String::new()
    };
    format!(
        "<domain type='{tipo}'>
  <name>{n}</name>
  <uuid>{uuid}</uuid>
  <metadata><crewdeck:vm xmlns:crewdeck='{MARCA}' sistema='{sistema}'/></metadata>
  <memory unit='MiB'>{ram_mb}</memory>
  <currentMemory unit='MiB'>{ram_mb}</currentMemory>
  <vcpu>{cpu}</vcpu>
  {os}
  {rasgos}
  {cpu_modo}
  {reloj}
  <on_poweroff>destroy</on_poweroff><on_reboot>restart</on_reboot><on_crash>destroy</on_crash>
  <devices>
    {disco_xml}
    <disk type='file' device='cdrom'><driver name='qemu' type='raw'/>{cd}<target dev='sda' bus='sata'/><readonly/></disk>
    {extra}
    {red}
    <graphics type='vnc'><listen type='socket'/></graphics>
    <video><model type='{video}'/></video>
    <controller type='usb' model='qemu-xhci'/>
    <input type='tablet' bus='usb'/>
    <serial type='pty'/><console type='pty'/>
    <memballoon model='virtio'/>
    <rng model='virtio'><backend model='random'>/dev/urandom</backend></rng>
  </devices>
</domain>
",
        tipo = if kvm { "kvm" } else { "qemu" },
        n = xml_esc(nombre),
        cpu_modo = if kvm { "<cpu mode='host-passthrough'/>" } else { "" },
        reloj = if win {
            "<clock offset='localtime'><timer name='rtc' tickpolicy='catchup'/><timer name='pit' tickpolicy='delay'/><timer name='hpet' present='no'/><timer name='hypervclock' present='yes'/></clock>"
        } else {
            "<clock offset='utc'/>"
        },
        red = xml_red(casa, if win { "e1000e" } else { "virtio" }),
        video = if win { "vga" } else { "virtio" },
    )
}

/// Red «casa»: la interfaz por cable de la ruta por defecto (macvtap no funciona sobre wifi, ni sobre puentes o
/// interfaces virtuales). La elige root, no el núcleo.
pub(crate) fn interfaz_casa() -> Result<String, String> {
    let o = crate::ayudante::orden("ip", &["-j", "route", "show", "default"], None).map_err(|_| "No se pudo leer la red del servidor".to_string())?;
    let rutas: Vec<Value> = serde_json::from_str(&o).unwrap_or_default();
    let dev = rutas.iter().find_map(|r| r["dev"].as_str().map(String::from)).ok_or("El servidor no tiene salida a la red: la red de casa no está disponible")?;
    interfaz_vale(&dev)?;
    Ok(dev)
}

fn interfaz_vale(dev: &str) -> Result<(), String> {
    if dev.is_empty() || dev.len() > 15 || !dev.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.') {
        return Err("La interfaz de red del servidor tiene un nombre raro: la red de casa no está disponible".into());
    }
    let base = format!("/sys/class/net/{dev}");
    if std::path::Path::new(&format!("{base}/wireless")).exists() || std::path::Path::new(&format!("{base}/phy80211")).exists() {
        return Err("El servidor sale a la red por wifi: la red de casa necesita cable (usa «solo salida a internet»)".into());
    }
    if !std::path::Path::new(&format!("{base}/device")).exists() || std::path::Path::new(&format!("{base}/bridge")).exists() {
        return Err("El servidor sale a la red por una interfaz virtual o un puente: la red de casa necesita una tarjeta de red de verdad".into());
    }
    Ok(())
}

/// El CD de controladores virtio-win, si ya se descargó (el más nuevo).
fn controladores() -> Option<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir_iso()).ok()?.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| n.starts_with("virtio-win") && nombre_iso_valido(n)).collect();
    v.sort();
    v.pop().and_then(|n| ruta_iso(&n).ok())
}

pub(crate) fn uuid_nuevo_raiz() -> Result<String, String> {
    uuid_nuevo()
}

fn uuid_nuevo() -> Result<String, String> {
    let u = std::fs::read_to_string("/proc/sys/kernel/random/uuid").map_err(|e| e.to_string())?.trim().to_lowercase();
    uuid_valido(&u).then_some(u).ok_or_else(|| "No se pudo crear el identificador".into())
}

fn ruta_iso(nombre: &str) -> Result<String, String> {
    if !nombre_iso_valido(nombre) {
        return Err("Nombre de ISO no válido".into());
    }
    let p = format!("{}/{nombre}", dir_iso());
    let m = std::fs::symlink_metadata(&p).map_err(|_| "Ese ISO no está".to_string())?;
    if !m.file_type().is_file() {
        return Err("Ese ISO no está".into());
    }
    Ok(p)
}

/// Los discos de una máquina (rutas de archivo, sin los CD).
pub(crate) fn discos(u: &str) -> Result<Vec<String>, String> {
    Ok(virsh(&["domblklist", u, "--details"])?
        .lines()
        .filter_map(|l| {
            let c: Vec<&str> = l.split_whitespace().collect();
            (c.len() >= 4 && c[0] == "file" && c[1] == "disk").then(|| c[3..].join(" "))
        })
        .collect())
}

pub(crate) fn disco_nuestro(p: &str) -> bool {
    let pre = format!("{}/", dir_discos());
    p.strip_prefix(&pre).is_some_and(|r| !r.is_empty() && !r.contains('/') && !r.contains(".."))
}

pub(crate) fn apagada(a: &Value) -> Result<String, String> {
    let (u, e) = propia(a)?;
    if e != "apagada" {
        return Err("Apágala primero".into());
    }
    Ok(u)
}

/// ¿Alguna máquina usa este ISO?
fn iso_en_uso(p: &str) -> Result<bool, String> {
    for (u, _) in estados()? {
        if virsh(&["domblklist", &u, "--details"])?.lines().any(|l| l.ends_with(p)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Pasa un ISO de la entrada a la carpeta de libvirt: sin seguir enlaces, un solo nombre en el disco, y con la
/// firma «CD001» de un ISO 9660 (también la llevan los de Windows, que son UDF con puente ISO).
fn iso_guardar(nombre: &str) -> Result<Value, String> {
    use std::io::{Read, Seek, SeekFrom};
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    if !nombre_iso_valido(nombre) {
        return Err("Nombre de ISO no válido".into());
    }
    // La carpeta de entrada es del usuario crewdeck: tiene que ser una carpeta de verdad, no un enlace a otro sitio
    // (O_NOFOLLOW solo protege el último trozo de la ruta).
    let dir = entrada_root();
    if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_dir()) {
        return Err("La carpeta de entrada de los ISO no es una carpeta normal".into());
    }
    let origen = dir.join(nombre);
    let mut f = std::fs::OpenOptions::new().read(true).custom_flags(O_NOFOLLOW).open(&origen).map_err(|_| "No encuentro el ISO subido".to_string())?;
    let m = f.metadata().map_err(|e| e.to_string())?;
    if !m.file_type().is_file() || m.nlink() != 1 {
        return Err("Eso no es un archivo normal".into());
    }
    let mut firma = [0u8; 5];
    f.seek(SeekFrom::Start(0x8001)).and_then(|_| f.read_exact(&mut firma)).map_err(|_| "Eso no es una imagen ISO".to_string())?;
    if &firma != b"CD001" {
        return Err("Eso no es una imagen ISO".into());
    }
    std::fs::create_dir_all(dir_iso()).map_err(|e| e.to_string())?;
    let destino = format!("{}/{nombre}", dir_iso());
    if Ruta::new(&destino).symlink_metadata().is_ok() {
        let _ = std::fs::remove_file(&origen);
        return Err("Ya hay un ISO con ese nombre".into());
    }
    let tmp = format!("{}/.llegando-{nombre}", dir_iso());
    let _ = std::fs::remove_file(&tmp);
    match std::fs::rename(&origen, &tmp) {
        Ok(()) => {
            // Lo movido tiene que ser lo que se abrió y comprobó (nadie lo cambió por otra cosa entre medias).
            let n = std::fs::symlink_metadata(&tmp).map_err(|e| e.to_string())?;
            if n.ino() != m.ino() || n.dev() != m.dev() || !n.file_type().is_file() || n.nlink() != 1 {
                let _ = std::fs::remove_file(&tmp);
                return Err("El archivo cambió mientras se guardaba".into());
            }
        }
        Err(_) => {
            // Otro sistema de archivos: se copia desde el archivo ya abierto.
            f.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
            let mut o = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).map_err(|e| e.to_string())?;
            std::io::copy(&mut f, &mut o).map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                format!("No se pudo copiar el ISO: {e}")
            })?;
            let _ = std::fs::remove_file(&origen);
        }
    }
    std::os::unix::fs::chown(&tmp, Some(0), Some(0)).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o644)).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &destino).map_err(|e| e.to_string())?;
    Ok(json!({ "nombre": nombre, "tamano": m.len() }))
}

fn isos() -> Value {
    let mut v: Vec<Value> = std::fs::read_dir(dir_iso())
        .map(|d| {
            d.flatten()
                .filter_map(|x| {
                    let n = x.file_name().to_string_lossy().to_string();
                    let m = x.path().symlink_metadata().ok()?;
                    (m.file_type().is_file() && nombre_iso_valido(&n)).then(|| json!({ "nombre": n, "tamano": m.len() }))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|x| x["nombre"].as_str().unwrap_or("").to_lowercase());
    json!(v)
}

fn num(a: &Value, k: &str) -> Result<u64, String> {
    a[k].as_u64().ok_or_else(|| format!("Falta «{k}»"))
}

fn crear(a: &Value) -> Result<Value, String> {
    let nombre = a["nombre"].as_str().unwrap_or("");
    let sistema = a["sistema"].as_str().unwrap_or("");
    if !nombre_valido(nombre) {
        return Err("Nombre no válido: hasta 40 letras, números, espacios, - _ .".into());
    }
    if !sistema_valido(sistema) {
        return Err("Sistema no válido".into());
    }
    let (cpu, ram, disco) = (num(a, "cpu")? as u32, num(a, "ram_mb")?, num(a, "disco_gb")?);
    comprobar_recursos(cpu, ram, Some(disco), limites())?;
    let casa = match a["red"].as_str().unwrap_or("nat") {
        "nat" => None,
        "casa" => Some(interfaz_casa()?),
        _ => return Err("Red no válida".into()),
    };
    let iso = match a["iso"].as_str().filter(|x| !x.is_empty()) {
        Some(i) => Some(ruta_iso(i)?),
        None => None,
    };
    // Desde una plantilla: se copia entera (sin discos encadenados) y, si se pide más grande, se agranda.
    let plantilla = match a["plantilla"].as_str().filter(|x| !x.is_empty()) {
        Some(p) => {
            let ruta = crate::vms_instantaneas::ruta_plantilla(p)?;
            let t = crate::vms_instantaneas::tamano_virtual(&ruta)?;
            if disco * GB < t {
                return Err(format!("Disco: la plantilla ya ocupa {} GB, no puede ser menos", t.div_ceil(GB)));
            }
            Some((ruta, t))
        }
        None => None,
    };
    if estados()?.iter().any(|(u, _)| virsh(&["domname", u]).is_ok_and(|n| n.trim() == nombre)) {
        return Err("Ya hay una máquina con ese nombre".into());
    }
    let r = crate::vms::requisitos();
    if r["listo"] != true {
        return Err(r["ayuda"].as_str().unwrap_or("Este servidor no está listo para máquinas virtuales").into());
    }
    let u = uuid_nuevo()?;
    std::fs::create_dir_all(dir_discos()).map_err(|e| e.to_string())?;
    let disco_p = format!("{}/{u}.qcow2", dir_discos());
    match &plantilla {
        Some((p, t)) => {
            let copia = crate::ayudante::orden("qemu-img", &["convert", "-q", "-O", "qcow2", p, &disco_p], None)
                .map_err(|m| format!("No se pudo copiar la plantilla: {m}"))
                .and_then(|_| if disco * GB > *t { crate::ayudante::orden("qemu-img", &["resize", "-q", &disco_p, &format!("{disco}G")], None).map_err(|m| format!("No se pudo agrandar el disco: {m}")) } else { Ok(String::new()) });
            if let Err(m) = copia {
                let _ = std::fs::remove_file(&disco_p);
                return Err(m);
            }
        }
        None => {
            crate::ayudante::orden("qemu-img", &["create", "-q", "-f", "qcow2", &disco_p, &format!("{disco}G")], None).map_err(|m| format!("No se pudo crear el disco: {m}"))?;
        }
    }
    let x = xml(nombre, &u, sistema, cpu, ram, &disco_p, iso.as_deref(), !crate::vms::sin_kvm(), casa.as_deref(), controladores().as_deref());
    if let Err(m) = crate::ayudante::orden("virsh", &["-q", "-c", "qemu:///system", "define", "/dev/stdin"], Some(&x)) {
        let _ = std::fs::remove_file(&disco_p);
        return Err(format!("libvirt no aceptó la máquina: {m}"));
    }
    if a["al_arrancar"] == true {
        let _ = virsh(&["autostart", &u]);
    }
    Ok(json!({ "id": u }))
}

fn cambiar(a: &Value) -> Result<Value, String> {
    let u = apagada(a)?;
    let info = virsh(&["dominfo", &u])?;
    let cpu = a["cpu"].as_u64().map(|x| x as u32);
    let ram = a["ram_mb"].as_u64();
    if cpu.is_some() || ram.is_some() {
        let actual_cpu = campo(&info, "CPU(s)").parse().unwrap_or(1);
        let actual_ram = campo(&info, "Max memory").split_whitespace().next().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0) / 1024;
        comprobar_recursos(cpu.unwrap_or(actual_cpu), ram.unwrap_or(actual_ram), None, limites())?;
    }
    if let Some(n) = a["nombre"].as_str().filter(|n| *n != campo(&info, "Name")) {
        if !nombre_valido(n) {
            return Err("Nombre no válido: hasta 40 letras, números, espacios, - _ .".into());
        }
        if estados()?.iter().any(|(x, _)| *x != u && virsh(&["domname", x]).is_ok_and(|m| m.trim() == n)) {
            return Err("Ya hay una máquina con ese nombre".into());
        }
        virsh(&["domrename", &u, n])?;
    }
    if let Some(c) = cpu {
        let c = c.to_string();
        // Subir: primero el máximo; bajar: primero las actuales.
        if virsh(&["setvcpus", &u, &c, "--config", "--maximum"]).is_err() {
            virsh(&["setvcpus", &u, &c, "--config"])?;
            virsh(&["setvcpus", &u, &c, "--config", "--maximum"])?;
        } else {
            virsh(&["setvcpus", &u, &c, "--config"])?;
        }
    }
    if let Some(r) = ram {
        let r = format!("{r}M");
        virsh(&["setmaxmem", &u, &r, "--config"])?;
        virsh(&["setmem", &u, &r, "--config"])?;
    }
    if let Some(r) = a["red"].as_str() {
        let casa = match r {
            "nat" => None,
            "casa" => Some(interfaz_casa()?),
            _ => return Err("Red no válida".into()),
        };
        let x = virsh(&["dumpxml", "--inactive", &u])?;
        let ahora_casa = x.contains("<interface type='direct'") || x.contains("<interface type=\"direct\"");
        if ahora_casa != casa.is_some() {
            let modelo = if x.contains("model type='e1000e'") || x.contains("model type=\"e1000e\"") { "e1000e" } else { "virtio" };
            let _ = virsh(&["detach-interface", &u, if ahora_casa { "direct" } else { "network" }, "--config"]);
            crate::ayudante::orden("virsh", &["-q", "-c", "qemu:///system", "attach-device", &u, "/dev/stdin", "--config"], Some(&xml_red(casa.as_deref(), modelo)))
                .map_err(|m| format!("No se pudo cambiar la red: {m}"))?;
        }
    }
    if let Some(i) = a.get("iso").filter(|x| !x.is_null()) {
        match i.as_str().filter(|x| !x.is_empty()) {
            Some(n) => {
                let p = ruta_iso(n)?;
                virsh(&["change-media", &u, "sda", &p, "--insert", "--config", "--force"]).or_else(|_| virsh(&["change-media", &u, "sda", &p, "--update", "--config", "--force"]))?;
            }
            None => {
                let _ = virsh(&["change-media", &u, "sda", "--eject", "--config", "--force"]);
            }
        }
    }
    Ok(json!({ "ok": true }))
}

fn agrandar(a: &Value) -> Result<Value, String> {
    let u = apagada(a)?;
    let nuevo = num(a, "tamano_gb")?;
    let d = discos(&u)?.into_iter().next().ok_or("Esta máquina no tiene disco")?;
    if !disco_nuestro(&d) {
        return Err("Ese disco no es de Crewdeck: no se toca".into());
    }
    let info: Value = serde_json::from_str(&crate::ayudante::orden("qemu-img", &["info", "--output=json", "-U", &d], None)?).map_err(|e| e.to_string())?;
    let actual = info["virtual-size"].as_u64().unwrap_or(0) / GB;
    if nuevo <= actual {
        return Err(format!("Solo se puede agrandar: ahora tiene {actual} GB"));
    }
    let (_, _, libre) = limites();
    if nuevo - actual + 10 > libre {
        return Err(format!("No hay sitio: quedarían menos de 10 GB libres ({libre} GB libres ahora)"));
    }
    crate::ayudante::orden("qemu-img", &["resize", "-q", &d, &format!("{nuevo}G")], None)?;
    Ok(json!({ "tamano_gb": nuevo }))
}

fn borrar(a: &Value) -> Result<Value, String> {
    let u = apagada(a)?;
    let nombre = virsh(&["domname", &u])?.trim().to_string();
    if a["nombre"].as_str() != Some(nombre.as_str()) {
        return Err("Escribe el nombre de la máquina para borrarla".into());
    }
    let ds = discos(&u)?;
    if let Some(x) = ds.iter().find(|d| !disco_nuestro(d)) {
        return Err(format!("Tiene un disco fuera de la carpeta de Crewdeck ({x}): no se borra"));
    }
    let _ = virsh(&["autostart", "--disable", &u]);
    virsh(&["undefine", &u, "--nvram", "--snapshots-metadata"]).or_else(|_| virsh(&["undefine", &u, "--snapshots-metadata"]))?;
    for d in ds {
        let _ = std::fs::remove_file(&d);
    }
    Ok(json!({ "ok": true }))
}

/// Las acciones de V2. `None` si no es de aquí.
pub fn atender_root(accion: &str, a: &Value) -> Option<Result<Value, String>> {
    Some(match accion {
        "vm_isos" => Ok(isos()),
        "vm_iso_guardar" => iso_guardar(a["nombre"].as_str().unwrap_or("")),
        "vm_iso_borrar" => (|| {
            let p = ruta_iso(a["nombre"].as_str().unwrap_or(""))?;
            if iso_en_uso(&p)? {
                return Err("Una máquina usa ese ISO: quítaselo primero".into());
            }
            std::fs::remove_file(&p).map(|_| json!({ "ok": true })).map_err(|e| e.to_string())
        })(),
        "vm_crear" => crear(a),
        "vm_cambiar" => cambiar(a),
        "vm_disco" => agrandar(a),
        "vm_borrar" => borrar(a),
        _ => return None,
    })
}

// ---------- Lado del panel ----------

/// Sistemas que se pueden descargar: lista fija, con la suma que publica cada proyecto (no hay campo para una URL).
struct Conocido {
    id: &'static str,
    nombre: &'static str,
    sistema: &'static str,
    /// Archivo de sumas (o de versiones, en Alpine) y carpeta donde están los ISO.
    lista: &'static str,
    carpeta: &'static str,
    prefijo: &'static str,
    sufijo: &'static str,
    /// Proyectos que no publican la suma del ISO (virtio-win): versión fija con su sha256, comprobada a mano.
    fija: Option<(&'static str, &'static str)>,
}

const CONOCIDOS: &[Conocido] = &[
    Conocido { id: "alpine", nombre: "Alpine Linux (virtual, muy ligero)", sistema: "linux", lista: "https://dl-cdn.alpinelinux.org/alpine/latest-stable/releases/x86_64/latest-releases.yaml", carpeta: "https://dl-cdn.alpinelinux.org/alpine/latest-stable/releases/x86_64/", prefijo: "alpine-virt-", sufijo: "-x86_64.iso", fija: None },
    Conocido { id: "debian", nombre: "Debian (instalación por red)", sistema: "linux", lista: "https://cdimage.debian.org/debian-cd/current/amd64/iso-cd/SHA256SUMS", carpeta: "https://cdimage.debian.org/debian-cd/current/amd64/iso-cd/", prefijo: "debian-", sufijo: "-amd64-netinst.iso", fija: None },
    Conocido { id: "ubuntu-server", nombre: "Ubuntu Server 24.04 LTS", sistema: "linux", lista: "https://releases.ubuntu.com/24.04/SHA256SUMS", carpeta: "https://releases.ubuntu.com/24.04/", prefijo: "ubuntu-24.04", sufijo: "-live-server-amd64.iso", fija: None },
    Conocido { id: "virtio-win", nombre: "Controladores para Windows (virtio-win)", sistema: "windows", lista: "", carpeta: "https://fedorapeople.org/groups/virt/virtio-win/direct-downloads/archive-virtio/virtio-win-0.1.302-1/", prefijo: "virtio-win-", sufijo: ".iso", fija: Some(("virtio-win-0.1.302.iso", "303f7ae40dad495d6ae474fdc571df58958a4dbc5c37a522d80f9a203867949d")) },
];

/// Del archivo de sumas (o del YAML de Alpine): (archivo, sha256) del ISO que buscamos.
pub(crate) fn elegir(c_prefijo: &str, c_sufijo: &str, texto: &str) -> Option<(String, String)> {
    let vale = |f: &str| f.starts_with(c_prefijo) && f.ends_with(c_sufijo) && nombre_iso_valido(f);
    // SHA256SUMS: «<suma> *<archivo>» o «<suma>  <archivo>».
    for l in texto.lines() {
        let mut p = l.split_whitespace();
        if let (Some(s), Some(f)) = (p.next(), p.next()) {
            let f = f.trim_start_matches('*');
            if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) && vale(f) {
                return Some((f.to_string(), s.to_lowercase()));
            }
        }
    }
    // latest-releases.yaml: bloques con «file:» y «sha256:».
    let mut archivo = None;
    for l in texto.lines() {
        let l = l.trim().trim_start_matches("- ");
        if l.starts_with("title:") || l.starts_with("flavor:") && archivo.is_some() {
            archivo = None;
        }
        if let Some(f) = l.strip_prefix("file:").map(str::trim).filter(|f| vale(f)) {
            archivo = Some(f.to_string());
        }
        if let (Some(f), Some(s)) = (&archivo, l.strip_prefix("sha256:").map(str::trim)) {
            if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Some((f.clone(), s.to_lowercase()));
            }
        }
    }
    None
}

#[derive(Clone)]
struct Trabajo {
    id: String,
    nombre: String,
    estado: &'static str,
    bajado: u64,
    total: u64,
    error: Option<String>,
}

fn trabajos() -> &'static Mutex<Vec<Trabajo>> {
    static T: OnceLock<Mutex<Vec<Trabajo>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(vec![]))
}

fn poner(id: &str, f: impl FnOnce(&mut Trabajo)) {
    if let Some(t) = trabajos().lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|t| t.id == id) {
        f(t);
    }
}

fn base_descargas() -> Option<String> {
    // Solo para pruebas: otra dirección para las listas y los ISO.
    std::env::var("CREWDECK_ISO_BASE").ok().filter(|u| u.starts_with("http"))
}

fn url(u: &str) -> String {
    match base_descargas() {
        Some(b) => format!("{}/{}", b.trim_end_matches('/'), u.split("://").nth(1).unwrap_or(u)),
        None => u.to_string(),
    }
}

async fn curl(args: &[&str]) -> Result<Vec<u8>, String> {
    let o = tokio::process::Command::new("curl").args(["-fsSL", "--proto", "=https", "--proto-redir", "=https", "--max-time", "60"]).args(args).kill_on_drop(true).output().await.map_err(|_| "Falta curl en el equipo".to_string())?;
    if o.status.success() {
        Ok(o.stdout)
    } else {
        Err(String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("falló").to_string())
    }
}

async fn descargar(e: Estado, id: String, c: &'static Conocido) {
    let fin = |error: Option<String>| {
        let id = id.clone();
        move || poner(&id, |t| {
            t.estado = if error.is_some() { "error" } else { "hecho" };
            t.error = error;
        })
    };
    let (archivo, suma) = if let Some((f, h)) = c.fija {
        (f.to_string(), h.to_string())
    } else {
        let lista = match curl(&[&url(c.lista)]).await {
            Ok(b) => String::from_utf8_lossy(&b).to_string(),
            Err(m) => return fin(Some(format!("No se pudo leer la lista de {}: {m}", c.nombre)))(),
        };
        let Some(x) = elegir(c.prefijo, c.sufijo, &lista) else {
            return fin(Some(format!("No encontré el ISO de {} en su lista", c.nombre)))();
        };
        x
    };
    poner(&id, |t| t.nombre = archivo.clone());
    let dir = entrada(&e.0.config.datos);
    let _ = tokio::fs::create_dir_all(&dir).await;
    let tmp = dir.join(format!(".bajando-{archivo}"));
    let total = curl(&["-I", &url(&format!("{}{archivo}", c.carpeta))]).await.ok().and_then(|h| {
        String::from_utf8_lossy(&h).lines().rev().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|x| x.trim().parse::<u64>().ok()))
    });
    poner(&id, |t| t.total = total.unwrap_or(0));
    if total.is_some_and(|n| n > TOPE_ISO) {
        return fin(Some("Ese ISO es demasiado grande (hasta 20 GB)".into()))();
    }
    if !cabe_iso(&e.0.config.datos, total.unwrap_or(0)) {
        return fin(Some("No hay espacio en el servidor para ese ISO (siempre se dejan 2 GB libres)".into()))();
    }
    let mut h = match tokio::process::Command::new("curl")
        .args(["-fsSL", "--proto", "=https", "--proto-redir", "=https", "--max-time", "14400", "-o"])
        .arg(&tmp)
        .arg(url(&format!("{}{archivo}", c.carpeta)))
        .kill_on_drop(true)
        .spawn()
    {
        Ok(h) => h,
        Err(_) => return fin(Some("Falta curl en el equipo".into()))(),
    };
    loop {
        tokio::select! {
            r = h.wait() => {
                if !r.is_ok_and(|s| s.success()) {
                    let _ = tokio::fs::remove_file(&tmp).await;
                    return fin(Some("La descarga se cortó".into()))();
                }
                break;
            }
            _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {
                let n = tokio::fs::metadata(&tmp).await.map(|m| m.len()).unwrap_or(0);
                poner(&id, |t| t.bajado = n);
            }
        }
    }
    poner(&id, |t| t.estado = "comprobando");
    let t2 = tmp.clone();
    let calculada = tokio::task::spawn_blocking(move || -> Option<String> {
        use sha2::Digest;
        use std::io::Read;
        let mut f = std::fs::File::open(&t2).ok()?;
        let mut h = sha2::Sha256::new();
        let mut b = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut b).ok()?;
            if n == 0 {
                break;
            }
            h.update(&b[..n]);
        }
        Some(hex::encode(h.finalize()))
    })
    .await
    .ok()
    .flatten();
    if calculada.as_deref() != Some(suma.as_str()) {
        let _ = tokio::fs::remove_file(&tmp).await;
        return fin(Some("La suma del ISO no coincide con la publicada: se descartó".into()))();
    }
    let listo = dir.join(&archivo);
    if tokio::fs::rename(&tmp, &listo).await.is_err() {
        return fin(Some("No se pudo guardar".into()))();
    }
    let r = crate::vms::pedir("vm_iso_guardar", json!({ "nombre": archivo }), 1800).await;
    let _ = tokio::fs::remove_file(&listo).await;
    match r {
        Ok(_) => {
            crate::bitacora::anotar(&e, "sistema", &format!("Descargado el ISO {archivo} (suma comprobada)"), json!({ "ruta": "vms" }));
            fin(None)()
        }
        Err(x) => fin(Some(x.1))(),
    }
}

pub async fn isos_ver(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let l = crate::vms::pedir("vm_isos", json!({}), 30).await?;
    let nombres: Vec<String> = l.as_array().map(|v| v.iter().filter_map(|x| x["nombre"].as_str().map(String::from)).collect()).unwrap_or_default();
    let conocidos: Vec<Value> = CONOCIDOS
        .iter()
        .map(|c| json!({ "id": c.id, "nombre": c.nombre, "sistema": c.sistema, "descargado": nombres.iter().any(|n| n.starts_with(c.prefijo) && n.ends_with(c.sufijo)) }))
        .collect();
    let t: Vec<Value> = trabajos()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|t| json!({ "id": t.id, "nombre": t.nombre, "estado": t.estado, "bajado": t.bajado, "total": t.total, "error": t.error }))
        .collect();
    Ok(Json(json!({ "isos": l, "conocidos": conocidos, "trabajos": t })))
}

#[derive(Deserialize)]
pub struct Descargar {
    conocido: String,
}

pub async fn iso_descargar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Descargar>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let c = CONOCIDOS.iter().find(|c| c.id == p.conocido).ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese sistema no está en la lista"))?;
    let id = {
        let mut l = trabajos().lock().unwrap_or_else(|e| e.into_inner());
        if l.iter().any(|t| t.id.starts_with(c.id) && matches!(t.estado, "bajando" | "comprobando")) {
            return Err(error(StatusCode::CONFLICT, "Ya se está descargando"));
        }
        l.retain(|t| !t.id.starts_with(c.id));
        let id = format!("{}-{}", c.id, crate::datos::ahora());
        l.push(Trabajo { id: id.clone(), nombre: c.nombre.into(), estado: "bajando", bajado: 0, total: 0, error: None });
        id
    };
    crate::bitacora::anotar(&e, "sistema", &format!("{} mandó descargar {}", yo.usuario, c.nombre), json!({ "ruta": "vms" }));
    tokio::spawn(descargar(e.clone(), id.clone(), c));
    Ok((StatusCode::ACCEPTED, Json(json!({ "trabajo": id }))))
}

/// Tope de un ISO (los de Windows 11 rondan 6–7 GB) y lo que se deja libre siempre en la carpeta de datos.
const TOPE_ISO: u64 = 20 * GB;
const MARGEN_ISO: u64 = 2 * GB;

/// ¿Caben `bytes` más en la carpeta de datos dejando el margen? Si no se puede medir, se deja seguir.
fn cabe_iso(datos: &Ruta, bytes: u64) -> bool {
    crate::archivos::espacio(datos).1.is_none_or(|l| bytes.saturating_add(MARGEN_ISO) <= l)
}

#[derive(Deserialize)]
pub struct Subir {
    nombre: String,
}

/// `POST /api/vms/iso?nombre=` con el ISO en el cuerpo (sin límite de tamaño, como los respaldos).
pub async fn iso_subir(State(e): State<Estado>, h: HeaderMap, Query(q): Query<Subir>, cuerpo: axum::body::Body) -> R<(StatusCode, Json<Value>)> {
    use tokio::io::AsyncWriteExt;
    use tokio_stream::StreamExt;
    let yo = admin(&e, &h)?;
    let nombre = q.nombre.trim().replace(' ', "-");
    if !nombre_iso_valido(&nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "El archivo tiene que ser un .iso con un nombre sencillo (letras, números, . _ + -)"));
    }
    let anunciado = h.get(axum::http::header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
    if anunciado.is_some_and(|n| n > TOPE_ISO) {
        return Err(error(StatusCode::PAYLOAD_TOO_LARGE, "Ese archivo es demasiado grande para un ISO (hasta 20 GB)"));
    }
    if !cabe_iso(&e.0.config.datos, anunciado.unwrap_or(0)) {
        return Err(error(StatusCode::INSUFFICIENT_STORAGE, "No hay espacio en el servidor para ese ISO (siempre se dejan 2 GB libres)"));
    }
    let dir = entrada(&e.0.config.datos);
    tokio::fs::create_dir_all(&dir).await.map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo preparar la carpeta"))?;
    let destino = dir.join(&nombre);
    let tmp = dir.join(format!(".subiendo-{nombre}"));
    let mut f = tokio::fs::File::create(&tmp).await.map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo escribir"))?;
    let mut s = cuerpo.into_data_stream();
    let (mut llevo, mut medido) = (0u64, 0u64);
    while let Some(t) = s.next().await {
        let ok = match t {
            Ok(t) => {
                llevo += t.len() as u64;
                f.write_all(&t).await.is_ok()
            }
            Err(_) => false,
        };
        // Cada 256 MB se mira el espacio: nunca se llena el disco del servidor con una subida.
        let lleno = llevo > TOPE_ISO || (llevo - medido >= 256 * 1024 * 1024 && { medido = llevo; !cabe_iso(&e.0.config.datos, 0) });
        if !ok || lleno {
            drop(f);
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(if lleno && llevo > TOPE_ISO {
                error(StatusCode::PAYLOAD_TOO_LARGE, "Ese archivo es demasiado grande para un ISO (hasta 20 GB)")
            } else if lleno {
                error(StatusCode::INSUFFICIENT_STORAGE, "Se acabó el espacio en el servidor: la subida se paró (siempre se dejan 2 GB libres)")
            } else {
                error(StatusCode::BAD_REQUEST, "La subida se cortó o no hay espacio")
            });
        }
    }
    let _ = f.flush().await;
    drop(f);
    tokio::fs::rename(&tmp, &destino).await.map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    let r = crate::vms::pedir("vm_iso_guardar", json!({ "nombre": nombre }), 1800).await;
    let _ = tokio::fs::remove_file(&destino).await;
    let v = r?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} subió el ISO {nombre}", yo.usuario), json!({ "ruta": "vms" }));
    Ok((StatusCode::CREATED, Json(v)))
}

pub async fn iso_borrar(State(e): State<Estado>, h: HeaderMap, Path(nombre): Path<String>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    if !nombre_iso_valido(&nombre) {
        return Err(error(StatusCode::NOT_FOUND, "Ese ISO no está"));
    }
    let v = crate::vms::pedir("vm_iso_borrar", json!({ "nombre": nombre }), 60).await?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} borró el ISO {nombre}", yo.usuario), json!({ "ruta": "vms" }));
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct Nueva {
    nombre: String,
    sistema: String,
    #[serde(default)]
    iso: Option<String>,
    cpu: u32,
    ram_mb: u64,
    disco_gb: u64,
    #[serde(default)]
    red: Option<String>,
    #[serde(default)]
    al_arrancar: bool,
    /// Id de una plantilla (V4): el disco se copia de ella.
    #[serde(default)]
    plantilla: Option<String>,
}

pub async fn crear_api(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Nueva>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let nombre = p.nombre.trim().to_string();
    if !nombre_valido(&nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "Nombre no válido: hasta 40 letras, números, espacios, - _ ."));
    }
    if !sistema_valido(&p.sistema) {
        return Err(error(StatusCode::BAD_REQUEST, "Sistema no válido"));
    }
    if p.iso.as_deref().is_some_and(|i| !i.is_empty() && !nombre_iso_valido(i)) {
        return Err(error(StatusCode::BAD_REQUEST, "ISO no válido"));
    }
    let plantilla = p.plantilla.filter(|x| !x.is_empty());
    if plantilla.as_deref().is_some_and(|x| !crate::vms_instantaneas::id_plantilla_valido(x)) {
        return Err(error(StatusCode::BAD_REQUEST, "Plantilla no válida"));
    }
    let a = json!({ "nombre": nombre, "sistema": p.sistema, "iso": p.iso, "cpu": p.cpu, "ram_mb": p.ram_mb, "disco_gb": p.disco_gb, "red": p.red.unwrap_or_else(|| "nat".into()), "al_arrancar": p.al_arrancar, "plantilla": plantilla });
    // Copiar una plantilla puede tardar.
    let v = crate::vms::pedir("vm_crear", a, if plantilla.is_some() { 1800 } else { 120 }).await.map_err(|x| if x.0 == StatusCode::CONFLICT && !x.1.contains("Ya hay") { error(StatusCode::BAD_REQUEST, &x.1) } else { x })?;
    let id = v["id"].as_str().unwrap_or("").to_string();
    let _ = e.0.datos.c().execute("INSERT OR REPLACE INTO vm_marcas (vm, sistema) VALUES (?1, ?2)", rusqlite::params![id, p.sistema]);
    crate::bitacora::anotar(&e, "sistema", &format!("{} creó la máquina virtual «{nombre}» ({} CPU, {} MB, {} GB){}", yo.usuario, p.cpu, p.ram_mb, p.disco_gb, if plantilla.is_some() { ", desde una plantilla" } else { "" }), json!({ "ruta": "vms" }));
    crate::vms::despertador().notify_one();
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}

#[derive(Deserialize)]
pub struct Cambio {
    #[serde(default)]
    nombre: Option<String>,
    #[serde(default)]
    cpu: Option<u32>,
    #[serde(default)]
    ram_mb: Option<u64>,
    /// "" = sacar el ISO; ausente = no tocar.
    #[serde(default)]
    iso: Option<String>,
    /// "nat" o "casa"; ausente = no tocar.
    #[serde(default)]
    red: Option<String>,
}

pub async fn cambiar_api(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>, Json(p): Json<Cambio>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    if !uuid_valido(&id) {
        return Err(error(StatusCode::NOT_FOUND, "Esa máquina no existe"));
    }
    if p.nombre.as_deref().is_some_and(|n| !nombre_valido(n.trim())) {
        return Err(error(StatusCode::BAD_REQUEST, "Nombre no válido: hasta 40 letras, números, espacios, - _ ."));
    }
    if p.iso.as_deref().is_some_and(|i| !i.is_empty() && !nombre_iso_valido(i)) {
        return Err(error(StatusCode::BAD_REQUEST, "ISO no válido"));
    }
    if p.red.as_deref().is_some_and(|r| r != "nat" && r != "casa") {
        return Err(error(StatusCode::BAD_REQUEST, "Red no válida: «nat» o «casa»"));
    }
    let a = json!({ "id": id, "nombre": p.nombre.map(|n| n.trim().to_string()), "cpu": p.cpu, "ram_mb": p.ram_mb, "iso": p.iso, "red": p.red });
    let v = crate::vms::pedir("vm_cambiar", a, 60).await?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} cambió la máquina virtual {id}", yo.usuario), json!({ "ruta": "vms" }));
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct Disco {
    tamano_gb: u64,
}

pub async fn disco_api(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>, Json(p): Json<Disco>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    if !uuid_valido(&id) {
        return Err(error(StatusCode::NOT_FOUND, "Esa máquina no existe"));
    }
    let v = crate::vms::pedir("vm_disco", json!({ "id": id, "tamano_gb": p.tamano_gb }), 120).await?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} agrandó el disco de la máquina {id} a {} GB", yo.usuario, p.tamano_gb), json!({ "ruta": "vms" }));
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct Borrar {
    nombre: String,
    mi_contrasena: String,
}

pub async fn borrar_api(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path(id): Path<String>, Json(p): Json<Borrar>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    if !uuid_valido(&id) {
        return Err(error(StatusCode::NOT_FOUND, "Esa máquina no existe"));
    }
    let v = crate::vms::pedir("vm_borrar", json!({ "id": id, "nombre": p.nombre }), 120).await?;
    let c = e.0.datos.c();
    let _ = c.execute("DELETE FROM vm_permisos WHERE vm=?1", [&id]);
    let _ = c.execute("DELETE FROM vm_marcas WHERE vm=?1", [&id]);
    drop(c);
    crate::bitacora::anotar(&e, "sistema", &format!("{} borró la máquina virtual «{}» y sus discos", yo.usuario, p.nombre), json!({ "ruta": "vms" }));
    crate::vms::despertador().notify_one();
    Ok(Json(v))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn nombres() {
        assert!(nombre_valido("Ubuntu de pruebas") && nombre_valido("Casa-1.2_b") && nombre_valido("Máquina ñ"));
        for m in ["", " a", "a ", "-a", ".a", "a<b", "a'b", "a\"b", "a/b", "a&b", &"x".repeat(41)] {
            assert!(!nombre_valido(m), "{m}");
        }
        assert!(nombre_iso_valido("alpine-virt-3.21.3-x86_64.iso") && nombre_iso_valido("Win11_24H2_Spanish_x64.ISO"));
        for m in ["a.img", ".x.iso", "-x.iso", "../x.iso", "a b.iso", "a/b.iso", "x.iso\n"] {
            assert!(!nombre_iso_valido(m), "{m:?}");
        }
    }

    #[test]
    fn recursos() {
        let eq = (4, 8192, 100);
        assert!(comprobar_recursos(2, 2048, Some(20), eq).is_ok());
        assert!(comprobar_recursos(0, 2048, None, eq).is_err() && comprobar_recursos(5, 2048, None, eq).is_err());
        assert!(comprobar_recursos(1, 200, None, eq).is_err() && comprobar_recursos(1, 7169, None, eq).is_err() && comprobar_recursos(1, 7168, None, eq).is_ok());
        assert!(comprobar_recursos(1, 1024, Some(91), eq).is_err() && comprobar_recursos(1, 1024, Some(90), eq).is_ok() && comprobar_recursos(1, 1024, Some(0), eq).is_err());
    }

    #[test]
    fn el_xml() {
        let x = xml("Prueba 1", "0f8fad5b-d9cb-469f-a165-70867728950e", "linux", 2, 1024, "/var/lib/libvirt/images/crewdeck/discos/0f8fad5b-d9cb-469f-a165-70867728950e.qcow2", Some("/var/lib/libvirt/images/crewdeck/iso/a.iso"), true, None, None);
        assert!(x.contains("<name>Prueba 1</name>") && x.contains("sistema='linux'") && x.contains("<vcpu>2</vcpu>") && x.contains("type='kvm'"));
        assert!(x.contains("<listen type='socket'/>") && !x.contains("port=") && !x.contains("autoport"), "VNC sin puertos");
        assert!(x.contains("<source file='/var/lib/libvirt/images/crewdeck/iso/a.iso'/>"));
        assert!(x.contains("<interface type='network'><source network='default'/><model type='virtio'/>") && x.contains("bus='virtio'") && !x.contains("<tpm") && !x.contains("firmware='efi'"));
        let y = xml("A", "0f8fad5b-d9cb-469f-a165-70867728950e", "windows", 1, 512, "/d", None, false, Some("enp1s0"), Some("/var/lib/libvirt/images/crewdeck/iso/virtio-win-0.1.302.iso"));
        assert!(y.contains("type='qemu'") && !y.contains("host-passthrough") && y.contains("localtime"));
        // Windows 11: UEFI con arranque seguro y claves, SMM, TPM 2.0, disco SATA, red e1000e y el CD de controladores.
        assert!(y.contains("firmware='efi'") && y.contains("name='secure-boot'") && y.contains("name='enrolled-keys'") && y.contains("<smm state='on'/>"));
        assert!(y.contains("<tpm model='tpm-crb'><backend type='emulator' version='2.0'/></tpm>") && y.contains("target dev='sdc' bus='sata'") && y.contains("model type='e1000e'"));
        assert!(y.contains("<source file='/var/lib/libvirt/images/crewdeck/iso/virtio-win-0.1.302.iso'/><target dev='sdb'"));
        // Red de casa: macvtap en modo puente sobre la interfaz que eligió root.
        assert!(y.contains("<interface type='direct'><source dev='enp1s0' mode='bridge'/>"));
        assert_eq!(xml_red(Some("a'b"), "virtio"), "<interface type='direct'><source dev='a&apos;b' mode='bridge'/><model type='virtio'/></interface>");
        assert!(interfaz_vale("../x").is_err() && interfaz_vale("").is_err() && interfaz_vale("una-interfaz-larguisima").is_err());
        assert_eq!(xml_esc("<a'&\">"), "&lt;a&apos;&amp;&quot;&gt;");
        // Copias largas en un hilo aparte del ayudante; lo demás, en su bucle de uno en uno.
        assert!(crate::ayudante::accion_larga("vm_iso_guardar", &json!({})) && crate::ayudante::accion_larga("vm_plantilla_crear", &json!({ "id": "x" })));
        assert!(crate::ayudante::accion_larga("vm_crear", &json!({ "plantilla": "p1" })) && !crate::ayudante::accion_larga("vm_crear", &json!({ "plantilla": "" })));
        assert!(!crate::ayudante::accion_larga("vm_crear", &json!({})) && !crate::ayudante::accion_larga("cf_confirmar", &json!({})));
        // Cuentas sin desbordar con números enormes.
        assert!(comprobar_recursos(1, u64::MAX, None, (8, 8192, 100)).is_err() && comprobar_recursos(1, 1024, Some(u64::MAX), (8, 8192, 100)).is_err());
    }

    #[test]
    fn sumas_y_alpine() {
        let s = "abc\n0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef *ubuntu-24.04.3-desktop-amd64.iso\n\
                 1123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef *ubuntu-24.04.3-live-server-amd64.iso\n";
        assert_eq!(elegir("ubuntu-24.04", "-live-server-amd64.iso", s), Some(("ubuntu-24.04.3-live-server-amd64.iso".into(), "1123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into())));
        let y = "---\n-\n  title: \"Standard\"\n  flavor: alpine-standard\n  file: alpine-standard-3.21.3-x86_64.iso\n  sha256: aaaa456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n-\n  title: \"Virtual\"\n  flavor: alpine-virt\n  file: alpine-virt-3.21.3-x86_64.iso\n  sha256: bbbb456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n";
        assert_eq!(elegir("alpine-virt-", "-x86_64.iso", y).map(|x| x.1), Some("bbbb456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into()));
        assert_eq!(elegir("debian-", "-amd64-netinst.iso", y), None);
    }

    #[test]
    fn discos_de_crewdeck() {
        assert!(disco_nuestro("/var/lib/libvirt/images/crewdeck/discos/x.qcow2"));
        assert!(!disco_nuestro("/var/lib/libvirt/images/crewdeck/discos/../../x") && !disco_nuestro("/etc/shadow") && !disco_nuestro("/var/lib/libvirt/images/crewdeck/discos/a/b"));
    }
}
