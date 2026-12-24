//! Datos del propio servidor: CPU, RAM, temperatura, discos y red.

use serde::Serialize;
use sysinfo::{Components, Disks, Networks, System};

#[derive(Serialize)]
pub struct Cpu {
    pub modelo: String,
    pub nucleos: usize,
    /// Nada si el sistema no deja leerla (Android esconde /proc/stat).
    pub uso: Option<f32>,
}

#[derive(Serialize)]
pub struct Ram {
    pub total: u64,
    pub usada: u64,
}

#[derive(Serialize)]
pub struct Disco {
    pub nombre: String,
    pub montaje: String,
    pub sistema_archivos: String,
    pub tamano: u64,
    pub usado: u64,
    pub tipo: String,
    pub extraible: bool,
}

#[derive(Serialize)]
pub struct Interfaz {
    pub interfaz: String,
    /// "cable" o "wifi"
    pub tipo: String,
    /// Mb/s (solo cable, si el sistema lo informa)
    pub velocidad: Option<u32>,
    pub ipv4: Vec<String>,
    pub ipv6: Vec<String>,
    pub mac: String,
    pub recibido: u64,
    pub enviado: u64,
}

#[derive(Serialize)]
pub struct Resumen {
    pub equipo: String,
    pub so: String,
    pub kernel: String,
    pub cpu: Cpu,
    pub ram: Ram,
    pub temperatura: Option<f32>,
    pub discos: Vec<Disco>,
    pub red: Vec<Interfaz>,
    pub tiempo_encendido: u64,
}

pub fn nombre_equipo() -> String {
    System::host_name().unwrap_or_else(|| "servidor".into())
}

pub fn resumen() -> Resumen {
    let mut s = System::new();
    s.refresh_memory();
    s.refresh_cpu_usage();
    std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
    s.refresh_cpu_usage();
    let cpus = s.cpus();
    let modelo = cpus.first().map(|c| c.brand().trim().to_string()).unwrap_or_default();

    let temperatura = Components::new_with_refreshed_list()
        .iter()
        .filter(|c| {
            let l = c.label().to_lowercase();
            l.contains("package") || l.contains("tctl") || l.contains("cpu") || l.contains("coretemp")
        })
        .filter_map(|c| c.temperature())
        .fold(None, |m: Option<f32>, t| Some(m.map_or(t, |x| x.max(t))));

    let mut vistos = std::collections::HashSet::new();
    let mut discos: Vec<Disco> = Disks::new_with_refreshed_list()
        .iter()
        .filter(|d| {
            let fs = d.file_system().to_string_lossy().to_string();
            let m = d.mount_point().to_string_lossy().to_string();
            // Solo discos locales: las carpetas de red (cifs, nfs, fuse) van en «Carpetas».
            !["overlay", "tmpfs", "squashfs", "devtmpfs", "cifs", "smb3", "nfs", "nfs4", "9p", "virtiofs"].contains(&fs.as_str())
                && !fs.starts_with("fuse")
                && !m.starts_with("/snap") && !m.starts_with("/var/lib/docker") && !m.starts_with("/boot")
                && vistos.insert(d.name().to_string_lossy().to_string())
        })
        .map(|d| Disco {
            nombre: d.name().to_string_lossy().to_string(),
            montaje: d.mount_point().to_string_lossy().to_string(),
            sistema_archivos: d.file_system().to_string_lossy().to_string(),
            tamano: d.total_space(),
            usado: d.total_space().saturating_sub(d.available_space()),
            tipo: if d.name().to_string_lossy().contains("/dev/vd") || d.name().to_string_lossy().contains("/dev/xvd") { "virtual".into() } else { match d.kind() { sysinfo::DiskKind::HDD => "hdd", sysinfo::DiskKind::SSD => "ssd", _ => "desconocido" }.into() },
            extraible: d.is_removable(),
        })
        .collect();
    // Android no enseña sus discos: queda el espacio del almacenamiento donde vive la app.
    if crate::plataforma::es_android() && discos.is_empty() {
        if let (Some(tamano), Some(libre)) = crate::archivos::espacio(std::path::Path::new("/")) {
            discos.push(Disco { nombre: "Teléfono".into(), montaje: String::new(), sistema_archivos: String::new(), tamano, usado: tamano.saturating_sub(libre), tipo: "desconocido".into(), extraible: false });
        }
    }

    let mut red: Vec<Interfaz> = Networks::new_with_refreshed_list()
        .iter()
        .filter(|(n, _)| *n != "lo" && !n.starts_with("veth") && !n.starts_with("br-") && !n.starts_with("docker") && !n.starts_with("virbr"))
        .map(|(n, d)| {
            let (mut v4, mut v6) = (vec![], vec![]);
            for ip in d.ip_networks() {
                let t = format!("{}/{}", ip.addr, ip.prefix);
                if ip.addr.is_ipv4() { v4.push(t) } else if !ip.addr.to_string().starts_with("fe80") { v6.push(t) }
            }
            let sys = std::path::Path::new("/sys/class/net").join(n);
            let wifi = sys.join("wireless").exists();
            let velocidad = std::fs::read_to_string(sys.join("speed")).ok().and_then(|v| v.trim().parse::<i64>().ok()).filter(|v| *v > 0).map(|v| v as u32);
            Interfaz { interfaz: n.clone(), tipo: if wifi { "wifi" } else { "cable" }.into(), velocidad, ipv4: v4, ipv6: v6, mac: d.mac_address().to_string(), recibido: d.total_received(), enviado: d.total_transmitted() }
        })
        .collect();
    red.sort_by(|a, b| a.interfaz.cmp(&b.interfaz));

    Resumen {
        equipo: nombre_equipo(),
        so: System::long_os_version().unwrap_or_else(|| "Linux".into()),
        kernel: System::kernel_version().unwrap_or_default(),
        cpu: Cpu { modelo, nucleos: cpus.len(), uso: (!cpus.is_empty()).then(|| s.global_cpu_usage()) },
        ram: Ram { total: s.total_memory(), usada: s.used_memory() },
        temperatura,
        discos,
        red,
        tiempo_encendido: System::uptime(),
    }
}

/// Versión del motor de Docker, si el servicio puede usarlo.
pub fn docker_disponible() -> Option<String> {
    let s = std::process::Command::new("docker").args(["version", "-f", "{{.Server.Version}}"]).stderr(std::process::Stdio::null()).output().ok()?;
    s.status.success().then(|| String::from_utf8_lossy(&s.stdout).trim().to_string())
}

/// Punto de montaje que contiene `ruta` (el más largo de /proc/mounts que es prefijo de la ruta).
pub fn montaje_de(ruta: &str) -> Option<String> {
    let ruta = std::fs::canonicalize(ruta).map(|r| r.to_string_lossy().to_string()).unwrap_or_else(|_| ruta.to_string());
    let m = std::fs::read_to_string("/proc/mounts").ok()?;
    m.lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .map(|x| x.replace("\\040", " "))
        .filter(|x| x == "/" || ruta == *x || ruta.starts_with(&format!("{x}/")))
        .max_by_key(|x| x.len())
}
