//! Ayudante del sistema (DISENO §4): la única parte de Crewdeck que corre como root.
//! Escucha en un socket Unix que solo puede abrir el usuario `crewdeck`, acepta una lista cerrada de acciones,
//! valida cada argumento y vuelve a calcular por su cuenta qué discos están protegidos: no se fía del panel.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

pub const SOCKET: &str = "/run/crewdeck-ayudante/ayudante.sock";
/// Donde se montan los discos desde el panel. Solo lo que está aquí se puede desmontar.
pub const BASE_MONTAJES: &str = "/mnt/crewdeck";
const SISTEMA: [&str; 5] = ["/", "/boot", "/boot/efi", "/usr", "[SWAP]"];
const FS_MONTABLES: [&str; 7] = ["ext4", "xfs", "btrfs", "exfat", "vfat", "ntfs", "ntfs3"];
const FS_FORMATEAR: [&str; 4] = ["ext4", "xfs", "btrfs", "exfat"];
/// Montajes que vuelven al arrancar. Lo escribe solo el ayudante (root): el núcleo no puede colar nada aquí.
const ARCHIVO_MONTAJES: &str = "/etc/crewdeck/montajes.json";

// ---------- Cliente (lo usa el núcleo, sin privilegios) ----------

/// Pide una acción al ayudante. `Err` lleva un mensaje para la persona.
/// Socket al que habla el núcleo. `CREWDECK_AYUDANTE_SOCKET` solo para las pruebas locales (un ayudante de mentira);
/// el ayudante de verdad (root) escucha siempre en `SOCKET`.
pub(crate) fn socket() -> String {
    std::env::var("CREWDECK_AYUDANTE_SOCKET").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| SOCKET.to_string())
}

/// Las acciones que copian discos o imágenes enteras (pueden tardar minutos).
pub(crate) fn accion_larga(accion: &str, args: &Value) -> bool {
    match accion {
        "vm_iso_guardar" | "vm_plantilla_crear" => true,
        "vm_crear" => args["plantilla"].as_str().is_some_and(|p| !p.is_empty()),
        _ => false,
    }
}
static LARGAS: std::sync::Mutex<()> = std::sync::Mutex::new(());
static OCUPADAS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
fn vm_ocupada(id: &str) -> bool {
    OCUPADAS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|x| x == id)
}
fn marcar_ocupada(id: &str, si: bool) {
    let mut o = OCUPADAS.lock().unwrap_or_else(|e| e.into_inner());
    o.retain(|x| x != id);
    if si {
        o.push(id.to_string());
    }
}

pub async fn pedir(accion: &str, args: Value, espera: Duration) -> Result<Value, String> {
    let pedido = json!({ "accion": accion, "args": args }).to_string();
    let r = tokio::time::timeout(espera, async move {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let mut s = tokio::net::UnixStream::connect(socket()).await.map_err(|_| "El ayudante del sistema no está en marcha".to_string())?;
        s.write_all(pedido.as_bytes()).await.map_err(|e| e.to_string())?;
        s.write_all(b"\n").await.map_err(|e| e.to_string())?;
        let mut linea = String::new();
        tokio::io::BufReader::new(s).read_line(&mut linea).await.map_err(|e| e.to_string())?;
        serde_json::from_str::<Value>(&linea).map_err(|_| "Respuesta del ayudante no válida".to_string())
    })
    .await
    .map_err(|_| "El ayudante tardó demasiado en responder".to_string())??;
    match r["error"].as_str() {
        Some(m) => Err(m.to_string()),
        None => Ok(r["ok"].clone()),
    }
}

pub fn disponible() -> bool {
    Path::new(&socket()).exists()
}

// ---------- Servidor (root) ----------

pub(crate) fn id_de(archivo: &str, nombre: &str) -> Option<u32> {
    std::fs::read_to_string(archivo).ok()?.lines().find_map(|l| {
        let c: Vec<&str> = l.split(':').collect();
        (c.first() == Some(&nombre)).then(|| c.get(2)?.parse().ok()).flatten()
    })
}

pub fn servir() {
    if unsafe_geteuid() != 0 {
        eprintln!("El ayudante del sistema necesita correr como root (lo lanza el servicio crewdeck-ayudante).");
        std::process::exit(1)
    }
    let (Some(uid), Some(gid)) = (id_de("/etc/passwd", "crewdeck"), id_de("/etc/group", "crewdeck")) else {
        eprintln!("No existe el usuario crewdeck: instala Crewdeck primero.");
        std::process::exit(1)
    };
    // Nadie vuelca la memoria del ayudante (llave de la bóveda, contraseñas) y nada de ella va a la swap.
    crate::guardia::no_volcable();
    crate::guardia::bloquear_memoria();
    // Bóveda de secretos (imagen ext4 o LUKS con TPM) y modo blindado, antes de que el núcleo pueda pedir nada.
    eprintln!("Bóveda: {}", crate::boveda::al_arrancar());
    crate::guardia::al_arrancar();
    let _ = std::fs::create_dir_all(Path::new(SOCKET).parent().unwrap());
    let _ = std::fs::remove_file(SOCKET);
    let l = match std::os::unix::net::UnixListener::bind(SOCKET) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("No se pudo abrir {SOCKET}: {e}");
            std::process::exit(1)
        }
    };
    let _ = std::os::unix::fs::chown(SOCKET, Some(0), Some(gid));
    let _ = std::fs::set_permissions(SOCKET, std::fs::Permissions::from_mode(0o660));
    eprintln!("Ayudante del sistema escuchando en {SOCKET}");
    // Cada pocos segundos: el blindado que pidió el instalador (en cuanto haya administrador) y el espacio de la bóveda.
    std::thread::spawn(|| loop {
        crate::guardia::activar_si_pendiente();
        crate::boveda::vigilar_espacio();
        std::thread::sleep(std::time::Duration::from_secs(10));
    });
    // Portero de Docker: el núcleo ya no está en el grupo docker; habla con Docker por este socket filtrado.
    crate::portero::arrancar(uid, gid);
    if let Some(m) = crate::cortafuegos::apagar_si_quedo_pendiente() {
        eprintln!("Ayudante: {m}");
    }
    if let Some(m) = crate::red::deshacer_si_quedo_pendiente() {
        eprintln!("Al arrancar: {m}");
    }
    for (n, r) in remontar(uid, gid) {
        eprintln!("Al arrancar, {n}: {r}");
    }
    // De uno en uno: nunca dos operaciones de disco a la vez.
    for c in l.incoming().flatten() {
        let quien = peer_uid(&c);
        if quien != Some(uid) && quien != Some(0) {
            continue;
        }
        let _ = c.set_read_timeout(Some(Duration::from_secs(10)));
        let mut r = BufReader::new(&c);
        let mut linea = String::new();
        if r.read_line(&mut linea).is_err() || linea.len() > 16384 {
            continue;
        }
        // Quién llama: root (la salida de emergencia de la terminal) o el núcleo. Lo pone el ayudante, no el que pide.
        if let Ok(mut p) = serde_json::from_str::<Value>(&linea) {
            if p["args"].is_object() {
                p["args"]["_terminal"] = json!(quien == Some(0));
                linea = p.to_string();
            }
        }
        // Pantalla de una máquina virtual (V3): tras el «ok», esta conexión lleva el VNC en crudo, en un hilo aparte
        // para no parar al ayudante. El núcleo pone el límite de pantallas abiertas.
        if let Ok(p) = serde_json::from_str::<Value>(&linea) {
            if p["accion"] == "vm_pantalla" {
                match crate::vms::pantalla_root(&p["args"]) {
                    Ok(vnc) => {
                        let mut c = c;
                        if c.write_all(b"{\"ok\":true}\n").is_ok() {
                            let _ = c.set_read_timeout(None);
                            std::thread::spawn(move || empalmar(c, vnc));
                        }
                    }
                    Err(m) => {
                        eprintln!("Rechazado: {m}");
                        let mut c = c;
                        let _ = c.write_all(format!("{}\n", json!({ "error": m })).as_bytes());
                    }
                }
                continue;
            }
        }
        // Copias largas de máquinas virtuales (un ISO, un disco de plantilla): en un hilo aparte, de una en una, para que
        // el ayudante siga atendiendo (sobre todo la confirmación del cortafuegos, que tiene cuenta atrás). Mientras, esa
        // máquina no acepta otras órdenes.
        if let Ok(p) = serde_json::from_str::<Value>(&linea) {
            let acc = p["accion"].as_str().unwrap_or("").to_string();
            let id = p["args"]["id"].as_str().map(String::from);
            if acc.starts_with("vm_") && !matches!(acc.as_str(), "vm_lista" | "vm_estados" | "vm_requisitos") && id.as_deref().is_some_and(vm_ocupada) {
                let mut c = c;
                let _ = c.write_all(format!("{}\n", json!({ "error": "Esa máquina está ocupada copiando su disco: espera a que termine" })).as_bytes());
                continue;
            }
            if accion_larga(&acc, &p["args"]) {
                if let Some(i) = &id {
                    marcar_ocupada(i, true);
                }
                let _ = c.set_read_timeout(None);
                std::thread::spawn(move || {
                    let res = {
                        let _uno = LARGAS.lock().unwrap_or_else(|e| e.into_inner());
                        atender(&acc, &p["args"], uid, gid)
                    };
                    if let Some(i) = &id {
                        marcar_ocupada(i, false);
                    }
                    let out = match res {
                        Ok(v) => json!({ "ok": v }),
                        Err(m) => {
                            eprintln!("Rechazado: {m}");
                            json!({ "error": m })
                        }
                    };
                    let mut c = c;
                    let _ = c.write_all(format!("{out}\n").as_bytes());
                });
                continue;
            }
        }
        let mut sensible = false;
        let res = match serde_json::from_str::<Value>(&linea) {
            Ok(p) => {
                let acc = p["accion"].as_str().unwrap_or("");
                // Lo que lleva palabras de recuperación, PIN o contraseñas: su error nunca va al diario del sistema
                // (podría repetir lo tecleado, y root lee el diario).
                sensible = acc.starts_with("boveda_") || acc.starts_with("tpm_") || acc.starts_with("blindado_") || acc.starts_with("portero_");
                atender(acc, &p["args"], uid, gid)
            }
            Err(_) => Err("Pedido no válido".into()),
        };
        let mut linea = linea;
        crate::recuperacion::borrar_texto(&mut linea);
        let out = match res {
            Ok(v) => json!({ "ok": v }),
            Err(m) => {
                if sensible {
                    eprintln!("Rechazado (seguridad; el motivo va solo a quien lo pidió)");
                } else {
                    eprintln!("Rechazado: {m}");
                }
                json!({ "error": m })
            }
        };
        let mut c = c;
        let _ = c.write_all(format!("{out}\n").as_bytes());
    }
}

/// Copia en los dos sentidos hasta que uno cierra; entonces cierra los dos.
fn empalmar(a: std::os::unix::net::UnixStream, b: std::os::unix::net::UnixStream) {
    let (Ok(mut a2), Ok(mut b2)) = (a.try_clone(), b.try_clone()) else { return };
    let ida = std::thread::spawn(move || {
        let mut a = a;
        let mut b = b;
        let _ = std::io::copy(&mut a, &mut b);
        let _ = b.shutdown(std::net::Shutdown::Both);
        let _ = a.shutdown(std::net::Shutdown::Both);
    });
    let _ = std::io::copy(&mut b2, &mut a2);
    let _ = a2.shutdown(std::net::Shutdown::Both);
    let _ = b2.shutdown(std::net::Shutdown::Both);
    let _ = ida.join();
}

fn unsafe_geteuid() -> u32 {
    // Sin dependencias extra: el uid efectivo sale de /proc.
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("Uid:")).and_then(|l| l.split_whitespace().nth(2)).and_then(|x| x.parse().ok()))
        .unwrap_or(u32::MAX)
}

pub(crate) fn peer_uid(c: &std::os::unix::net::UnixStream) -> Option<u32> {
    peer(c).map(|x| x.1)
}

/// (pid, uid) del proceso del otro lado (SO_PEERCRED).
pub(crate) fn peer_pid(c: &std::os::unix::net::UnixStream) -> Option<i32> {
    peer(c).map(|x| x.0)
}

fn peer(c: &std::os::unix::net::UnixStream) -> Option<(i32, u32)> {
    use std::os::fd::AsRawFd;
    // SO_PEERCRED: pid, uid, gid del proceso del otro lado.
    #[repr(C)]
    struct Ucred {
        pid: i32,
        uid: u32,
        gid: u32,
    }
    extern "C" {
        fn getsockopt(fd: i32, level: i32, name: i32, val: *mut core::ffi::c_void, len: *mut u32) -> i32;
    }
    let mut cr = Ucred { pid: 0, uid: u32::MAX, gid: u32::MAX };
    let mut len = std::mem::size_of::<Ucred>() as u32;
    // SOL_SOCKET = 1, SO_PEERCRED = 17 en Linux.
    let r = unsafe { getsockopt(c.as_raw_fd(), 1, 17, &mut cr as *mut Ucred as *mut core::ffi::c_void, &mut len) };
    (r == 0).then_some((cr.pid, cr.uid))
}

pub(crate) fn orden(prog: &str, args: &[&str], entrada: Option<&str>) -> Result<String, String> {
    let mut c = Command::new(prog);
    c.args(args).env_clear().env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin").env("LANG", "C").stdout(Stdio::piped()).stderr(Stdio::piped());
    if entrada.is_some() {
        c.stdin(Stdio::piped());
    } else {
        c.stdin(Stdio::null());
    }
    let mut h = c.spawn().map_err(|_| format!("No está instalado: {prog}"))?;
    if let Some(e) = entrada {
        if let Some(mut s) = h.stdin.take() {
            let _ = s.write_all(e.as_bytes());
        }
    }
    let o = h.wait_with_output().map_err(|e| e.to_string())?;
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    if o.status.success() {
        Ok(out)
    } else {
        let err = String::from_utf8_lossy(&o.stderr);
        // La línea que explica: la que empieza por «ERROR» (netplan la pone antes de un traceback de Python), si no, la última no vacía.
        let lineas: Vec<&str> = err.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let motivo = lineas.iter().find(|l| l.starts_with("ERROR") || l.starts_with("Error:")).or(lineas.last()).copied().unwrap_or("sin detalle");
        Err(format!("{prog} falló: {}", motivo.chars().take(400).collect::<String>()))
    }
}

pub(crate) fn hay(prog: &str) -> bool {
    ["/usr/sbin/", "/usr/bin/", "/sbin/", "/bin/"].iter().any(|d| Path::new(&format!("{d}{prog}")).exists())
}

fn ruta_valida(r: &str) -> bool {
    r.strip_prefix("/dev/").is_some_and(|n| !n.is_empty() && n.len() <= 32 && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()))
}

pub fn nombre_montaje_valido(n: &str) -> bool {
    let mut c = n.chars();
    c.next().is_some_and(|x| x.is_ascii_alphanumeric()) && n.len() <= 40 && n.chars().all(|x| x.is_ascii_alphanumeric() || x == '-' || x == '_')
}

fn etiqueta_valida(e: &str) -> bool {
    e.len() <= 16 && e.chars().all(|x| x.is_ascii_alphanumeric() || x == '-' || x == '_')
}

/// Árbol de lsblk (todo el sistema), leído aquí mismo.
fn arbol() -> Result<Vec<Value>, String> {
    let s = orden("lsblk", &["--json", "--bytes", "--output", "NAME,PATH,TYPE,FSTYPE,UUID,MOUNTPOINTS,SIZE"], None)?;
    let v: Value = serde_json::from_str(&s).map_err(|_| "lsblk dio una respuesta rara".to_string())?;
    Ok(v["blockdevices"].as_array().cloned().unwrap_or_default())
}

fn montajes(d: &Value) -> Vec<String> {
    d["mountpoints"].as_array().map(|a| a.iter().filter_map(|m| m.as_str().map(String::from)).collect()).unwrap_or_default()
}

fn todos_los_montajes(d: &Value) -> Vec<String> {
    let mut m = montajes(d);
    for h in d["children"].as_array().into_iter().flatten() {
        m.extend(todos_los_montajes(h));
    }
    m
}

fn buscar<'a>(nodos: &'a [Value], ruta: &str) -> Option<&'a Value> {
    for n in nodos {
        if n["path"] == ruta {
            return Some(n);
        }
        if let Some(x) = n["children"].as_array().and_then(|h| buscar(h, ruta)) {
            return Some(x);
        }
    }
    None
}

/// Montaje que guarda los datos de Crewdeck (el más largo de /proc/mounts que contiene la carpeta).
fn montaje_datos() -> Option<String> {
    let datos = std::env::var("CREWDECK_DATOS").unwrap_or_else(|_| "/var/lib/crewdeck".into());
    crate::sistema::montaje_de(&datos)
}

/// Disco de arriba que contiene `ruta`, y si ese disco está protegido (sistema, swap o datos de Crewdeck).
fn disco_de(nodos: &[Value], ruta: &str) -> Option<(Value, bool)> {
    let datos = montaje_datos();
    nodos.iter().find(|d| d["path"] == ruta || buscar(d["children"].as_array().map(|v| v.as_slice()).unwrap_or(&[]), ruta).is_some()).map(|d| {
        let m = todos_los_montajes(d);
        let protegido = m.iter().any(|x| SISTEMA.contains(&x.as_str()) || Some(x) == datos.as_ref());
        (d.clone(), protegido)
    })
}

fn atender(accion: &str, a: &Value, uid: u32, gid: u32) -> Result<Value, String> {
    let ruta = a["ruta"].as_str().unwrap_or("");
    match accion {
        "estado" => Ok(json!({
            "version": crate::VERSION,
            "herramientas": {
                "smartctl": hay("smartctl"), "mdadm": hay("mdadm"), "ext4": hay("mkfs.ext4"), "xfs": hay("mkfs.xfs"), "btrfs": hay("mkfs.btrfs"),
                "exfat": hay("mkfs.exfat"), "sfdisk": hay("sfdisk"), "wipefs": hay("wipefs"),
            },
            "base_montajes": BASE_MONTAJES,
            "smb": Path::new("/usr/sbin/smbd").exists(),
        })),
        "smart" => {
            if !ruta_valida(ruta) {
                return Err("Dispositivo no válido".into());
            }
            let n = arbol()?;
            let d = buscar(&n, ruta).ok_or("Ese disco no existe")?;
            if d["type"] != "disk" {
                return Err("SMART se lee del disco entero, no de una partición".into());
            }
            // smartctl sale con bits de aviso aunque lea bien: se usa su JSON igualmente.
            let o = Command::new("smartctl")
                .args(["--all", "--json=c", ruta])
                .env_clear()
                .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
                .stdin(Stdio::null())
                .output()
                .map_err(|_| "No está instalado: smartctl (paquete smartmontools)".to_string())?;
            let v: Value = serde_json::from_slice(&o.stdout).map_err(|_| "smartctl no dio datos".to_string())?;
            Ok(resumen_smart(&v))
        }
        "montar" => {
            let nombre = a["nombre"].as_str().unwrap_or("");
            let solo_lectura = a["solo_lectura"].as_bool().unwrap_or(true);
            let al_arrancar = a["al_arrancar"].as_bool().unwrap_or(true);
            let (punto, uuid) = montar(ruta, nombre, solo_lectura, uid, gid)?;
            if al_arrancar {
                if let Some(u) = uuid.as_deref() {
                    let mut l = leer_montajes();
                    l.retain(|m| m["nombre"] != nombre && m["uuid"] != u);
                    l.push(json!({ "uuid": u, "nombre": nombre, "solo_lectura": solo_lectura }));
                    guardar_montajes(&l);
                }
            }
            Ok(json!({ "punto": punto, "solo_lectura": solo_lectura, "al_arrancar": al_arrancar && uuid.is_some() }))
        }
        "desmontar" => {
            let punto = a["punto"].as_str().unwrap_or("");
            let nombre = punto.strip_prefix(&format!("{BASE_MONTAJES}/")).unwrap_or("");
            if !nombre_montaje_valido(nombre) {
                return Err(format!("Solo se desmonta lo que montó Crewdeck (en {BASE_MONTAJES})"));
            }
            let montado = std::fs::read_to_string("/proc/mounts").unwrap_or_default().lines().any(|l| l.split_whitespace().nth(1) == Some(punto));
            if !montado {
                return Err("No está montado".into());
            }
            orden("umount", &[punto], None).map_err(|m| if m.contains("busy") { "Está en uso: cierra lo que lo use (apps, agentes, carpetas) y vuelve a intentarlo".into() } else { m })?;
            let _ = std::fs::remove_dir(punto);
            // Desmontar a mano también lo quita del arranque.
            let mut l = leer_montajes();
            let antes = l.len();
            l.retain(|m| m["nombre"] != nombre);
            if l.len() != antes {
                guardar_montajes(&l);
            }
            Ok(json!({ "punto": punto }))
        }
        "formatear" => {
            let fs = a["fs"].as_str().unwrap_or("");
            let etiqueta = a["etiqueta"].as_str().unwrap_or("");
            if !ruta_valida(ruta) || !FS_FORMATEAR.contains(&fs) || !etiqueta_valida(etiqueta) {
                return Err("Dispositivo, sistema de archivos o etiqueta no válidos".into());
            }
            let n = arbol()?;
            let (disco, protegido) = disco_de(&n, ruta).ok_or("Ese dispositivo no existe")?;
            if protegido {
                return Err("Ese disco tiene el sistema o los datos de Crewdeck: no se puede formatear desde el panel".into());
            }
            let d = buscar(&n, ruta).ok_or("Ese dispositivo no existe")?;
            if !d["type"].as_str().is_some_and(|t| t == "disk" || t == "part" || t.starts_with("raid")) {
                return Err("Solo se formatean discos, particiones o RAID".into());
            }
            if !todos_los_montajes(&disco).is_empty() {
                return Err("Hay algo montado en ese disco: desmóntalo primero".into());
            }
            let prog = format!("mkfs.{fs}");
            if !hay(&prog) {
                return Err(format!("Falta {prog} en este equipo"));
            }
            // Disco entero: tabla GPT nueva con una sola partición que ocupa todo.
            let destino = if d["type"] == "disk" {
                orden("wipefs", &["--all", "--quiet", ruta], None)?;
                let tipo = if fs == "exfat" { "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7" } else { "L" };
                orden("sfdisk", &["--quiet", "--wipe", "always", ruta], Some(&format!("label: gpt\n,,{tipo}\n")))?;
                let _ = orden("udevadm", &["settle", "--timeout=10"], None);
                let n2 = arbol()?;
                let p = buscar(&n2, ruta).and_then(|x| x["children"].as_array()).and_then(|h| h.first()).and_then(|h| h["path"].as_str()).ok_or("No apareció la partición nueva")?.to_string();
                p
            } else {
                orden("wipefs", &["--all", "--quiet", ruta], None)?;
                ruta.to_string()
            };
            let mut args: Vec<&str> = match fs {
                "ext4" => vec!["-F", "-q"],
                "xfs" | "btrfs" => vec!["-f"],
                _ => vec![],
            };
            if !etiqueta.is_empty() {
                args.extend(["-L", etiqueta]);
            }
            args.push(&destino);
            orden(&prog, &args, None)?;
            let _ = orden("udevadm", &["settle", "--timeout=10"], None);
            Ok(json!({ "ruta": destino, "fs": fs, "etiqueta": etiqueta }))
        }
        "puertos" => crate::red::puertos_root(),
        "cron_sistema" => crate::tareas::cron_sistema_root(),
        x if x.starts_with("red_") => crate::red::atender_root(x, a),
        x if x.starts_with("cf_") => crate::cortafuegos::atender_root(x, a),
        x if x.starts_with("energia_") => crate::energia::atender_root(x, a),
        x if x.starts_with("nfs_") => crate::nfs::atender_root(x, a),
        x if x.starts_with("remota_") => crate::remotas::atender_root(x, a, uid, gid),
        x if x.starts_with("ssh_") => crate::sshd::atender_root(x, a),
        x if x.starts_with("raid_") => {
            // Un disco para un RAID: entero, no protegido, sin nada montado y sin estar ya en otro RAID.
            let comprobar = |d: &str| -> Result<(), String> {
                if !ruta_valida(d) {
                    return Err(format!("Dispositivo no válido: {d}"));
                }
                let n = arbol()?;
                let nodo = buscar(&n, d).ok_or_else(|| format!("{d} no existe"))?;
                if nodo["type"] != "disk" {
                    return Err(format!("{d}: para un RAID se usan discos enteros"));
                }
                let (_, protegido) = disco_de(&n, d).ok_or_else(|| format!("{d} no existe"))?;
                if protegido {
                    return Err(format!("{d} tiene el sistema o los datos de Crewdeck"));
                }
                fn en_raid(v: &Value) -> bool {
                    v["children"].as_array().is_some_and(|h| h.iter().any(|x| x["type"].as_str().is_some_and(|t| t.starts_with("raid")) || en_raid(x)))
                }
                if en_raid(nodo) {
                    return Err(format!("{d} ya es parte de un RAID"));
                }
                if !todos_los_montajes(nodo).is_empty() {
                    return Err(format!("{d} tiene algo montado: desmóntalo primero"));
                }
                Ok(())
            };
            let montado = |dev: &str| arbol().ok().and_then(|n| buscar(&n, dev).map(|x| !todos_los_montajes(x).is_empty())).unwrap_or(true);
            crate::raid::atender_root(x, a, &comprobar, &montado)
        }
        x if x.starts_with("smb_") => crate::smb::atender_root(x, a),
        x if x.starts_with("respaldo_") => crate::respaldos::atender_root(x, a, gid),
        x if x.starts_with("vpn_") => crate::vpn::atender_root(x, a),
        x if x.starts_with("sede_") => crate::sedes::atender_root(x, a),
        "tunel_instalar" => Err("cloudflared se instala con «sudo crewdeck instalar-cloudflared»".into()),
        x if x.starts_with("instalar_") => crate::instalar::atender_root(x, a),
        x if x.starts_with("actualizar_") => crate::actualizar::atender_root(x, a),
        x if x.starts_with("tunel_") => crate::tunel::atender_root(x, a),
        x if x.starts_with("tailscale_") => crate::tailscale::atender_root(x, a),
        "vm_instalar" => Err("El motor de máquinas virtuales se instala con «sudo crewdeck instalar-vms»".into()),
        x if x.starts_with("vm_") => crate::vms::atender_root(x, a),
        x if x.starts_with("nube_") => crate::nubes::atender_root(x, a, uid, gid),
        x if x.starts_with("portero_") => crate::portero::atender_root(x, a),
        x if x.starts_with("blindado_") || x.starts_with("guardia_") || x.starts_with("tpm_") || x.starts_with("boveda_") || x == "hora_cambiar" => atender_seguridad(x, a),
        // Cuentas de los agentes en la bóveda (DISENO §5.2): solo la carpeta de ese agente, sin seguir enlaces.
        "cuenta_agente" => crate::boveda::cuenta_agente(a["id"].as_i64().unwrap_or(0)),
        "cuenta_agente_borrar" => crate::boveda::cuenta_agente_borrar(a["id"].as_i64().unwrap_or(0)),
        _ => Err("Acción desconocida".into()),
    }
}

/// Modo blindado y TPM (guardia.rs, boveda.rs). Lo que cambia la protección pide la contraseña de un administrador,
/// comprobada aquí con la copia del propio ayudante.
fn atender_seguridad(accion: &str, a: &Value) -> Result<Value, String> {
    let usuario = a["usuario"].as_str().unwrap_or("").trim().to_lowercase();
    let verificar = || crate::portero::verificar_admin(&usuario, a["contrasena"].as_str().unwrap_or(""), &a["admins"]);
    match accion {
        "guardia_estado" => Ok(json!({ "blindado": crate::guardia::estado(), "boveda": crate::boveda::estado() })),
        "guardia_eventos" => Ok(crate::guardia::eventos_desde(a["desde"].as_u64().unwrap_or(0))),
        "guardia_verificar" => Ok(crate::guardia::verificar(a["n"].as_u64().unwrap_or(0), a["h"].as_str().unwrap_or(""))),
        "boveda_estado" => Ok(crate::boveda::estado()),
        "hora_cambiar" => {
            verificar()?;
            crate::hora::cambiar_root(a)
        }
        "boveda_cuotas" => {
            verificar()?;
            crate::boveda::activar_cuotas(a["mb"].as_u64(), &usuario)
        }
        "blindado_activar" => {
            verificar()?;
            crate::guardia::activar(&usuario)
        }
        "blindado_desactivar" => {
            let terminal = a["_terminal"] == true;
            // Salida de emergencia sin ningún administrador conocido (recién instalado): basta con ser root.
            if !(terminal && !crate::portero::conoce_admins()) {
                verificar()?;
            }
            crate::guardia::desactivar(if usuario.is_empty() { "root" } else { &usuario }, if terminal { "terminal" } else { "web" })
        }
        "tpm_preparar" => {
            verificar()?;
            crate::boveda::preparar(a["modo"].as_str().unwrap_or(""), &usuario)
        }
        "tpm_confirmar" => crate::boveda::confirmar(a["id"].as_str().unwrap_or(""), &a["respuestas"]),
        "tpm_desactivar" => {
            verificar()?;
            crate::boveda::desactivar(&usuario)
        }
        "boveda_desbloquear" => crate::boveda::desbloquear(a["palabras"].as_str().unwrap_or("")),
        "boveda_pin" => crate::boveda::abrir_con_pin(a["pin"].as_str().unwrap_or("")),
        "tpm_pin_poner" => {
            verificar()?;
            crate::boveda::poner_pin(a["pin"].as_str().unwrap_or(""), &usuario)
        }
        "tpm_pin_quitar" => {
            verificar()?;
            crate::boveda::quitar_pin(a["palabras"].as_str().unwrap_or(""), &usuario)
        }
        "boveda_descartar" => {
            verificar()?;
            crate::boveda::descartar(&usuario)
        }
        _ => Err("Acción desconocida".into()),
    }
}

fn montar(ruta: &str, nombre: &str, solo_lectura: bool, uid: u32, gid: u32) -> Result<(String, Option<String>), String> {
    if !ruta_valida(ruta) || !nombre_montaje_valido(nombre) {
        return Err("Dispositivo o nombre no válidos (nombre: letras, números, - y _; hasta 40)".into());
    }
    let n = arbol()?;
    let d = buscar(&n, ruta).ok_or("Ese dispositivo no existe")?;
    let fs = d["fstype"].as_str().unwrap_or("");
    if !FS_MONTABLES.contains(&fs) {
        return Err(if fs.is_empty() { "No tiene sistema de archivos: formatéalo primero".into() } else { format!("No se puede montar un «{fs}» desde el panel") });
    }
    if !todos_los_montajes(d).is_empty() {
        return Err("Ya está montado".into());
    }
    let punto = format!("{BASE_MONTAJES}/{nombre}");
    if Path::new(&punto).exists() && std::fs::read_dir(&punto).map(|mut x| x.next().is_some()).unwrap_or(true) {
        return Err(format!("Ya existe {punto} y no está vacío: elige otro nombre"));
    }
    std::fs::create_dir_all(&punto).map_err(|e| e.to_string())?;
    let mut op = vec!["nosuid".to_string(), "nodev".to_string(), if solo_lectura { "ro".into() } else { "rw".into() }];
    let ajenos = matches!(fs, "vfat" | "exfat" | "ntfs" | "ntfs3");
    if ajenos {
        op.push(format!("uid={uid},gid={gid},umask=0002"));
    }
    let tipo = if fs == "ntfs" { "ntfs3" } else { fs };
    if let Err(m) = orden("mount", &["-t", tipo, "-o", &op.join(","), ruta, &punto], None) {
        let _ = std::fs::remove_dir(&punto);
        return Err(m);
    }
    if !solo_lectura && !ajenos {
        // La raíz del disco para el grupo crewdeck, sin tocar lo que ya hay dentro.
        let _ = std::os::unix::fs::chown(&punto, None, Some(gid));
        let _ = std::fs::set_permissions(&punto, std::fs::Permissions::from_mode(0o2775));
    }
    Ok((punto, d["uuid"].as_str().map(String::from)))
}

fn leer_montajes() -> Vec<Value> {
    std::fs::read(ARCHIVO_MONTAJES).ok().and_then(|b| serde_json::from_slice::<Vec<Value>>(&b).ok()).unwrap_or_default()
}

fn guardar_montajes(l: &[Value]) {
    let _ = std::fs::create_dir_all("/etc/crewdeck");
    let tmp = format!("{ARCHIVO_MONTAJES}.tmp");
    if std::fs::write(&tmp, serde_json::to_vec_pretty(l).unwrap_or_default()).is_ok() {
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644));
        let _ = std::fs::rename(&tmp, ARCHIVO_MONTAJES);
    }
}

fn uuid_valido(u: &str) -> bool {
    !u.is_empty() && u.len() <= 64 && u.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// Al arrancar: vuelve a montar lo guardado, buscando cada disco por su UUID (el nombre sdb puede cambiar).
fn remontar(uid: u32, gid: u32) -> Vec<(String, String)> {
    let l = leer_montajes();
    if l.is_empty() {
        return vec![];
    }
    let _ = orden("udevadm", &["settle", "--timeout=30"], None);
    let arbol = orden("lsblk", &["--json", "--output", "PATH,UUID"], None).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or(Value::Null);
    fn plano(v: &Value, out: &mut Vec<(String, String)>) {
        for d in v.as_array().into_iter().flatten() {
            if let (Some(p), Some(u)) = (d["path"].as_str(), d["uuid"].as_str()) {
                out.push((u.to_string(), p.to_string()));
            }
            plano(&d["children"], out);
        }
    }
    let mut pares = vec![];
    plano(&arbol["blockdevices"], &mut pares);
    l.iter()
        .map(|m| {
            let nombre = m["nombre"].as_str().unwrap_or("").to_string();
            let u = m["uuid"].as_str().unwrap_or("");
            let r = if !uuid_valido(u) {
                "entrada no válida".to_string()
            } else {
                match pares.iter().find(|(x, _)| x == u) {
                    None => "el disco no está conectado".to_string(),
                    Some((_, ruta)) => match montar(ruta, &nombre, m["solo_lectura"].as_bool().unwrap_or(true), uid, gid) {
                        Ok((p, _)) => format!("montado en {p}"),
                        Err(e) => e,
                    },
                }
            };
            (nombre, r)
        })
        .collect()
}

/// Lo importante de SMART, en datos sencillos (el panel lo explica en lenguaje normal).
fn resumen_smart(v: &Value) -> Value {
    let atributo = |id: u64| -> Option<u64> {
        v["ata_smart_attributes"]["table"].as_array()?.iter().find(|a| a["id"] == id).and_then(|a| a["raw"]["value"].as_u64())
    };
    let nvme = &v["nvme_smart_health_information_log"];
    json!({
        "disponible": v["smart_support"]["available"].as_bool().unwrap_or(!nvme.is_null()),
        "activado": v["smart_support"]["enabled"].as_bool().unwrap_or(!nvme.is_null()),
        "bien": v["smart_status"]["passed"].as_bool(),
        "modelo": v["model_name"], "serie": v["serial_number"], "firmware": v["firmware_version"],
        "temperatura": v["temperature"]["current"],
        "horas": v["power_on_time"]["hours"],
        "encendidos": v["power_cycle_count"],
        "reasignados": atributo(5),
        "pendientes": atributo(197),
        "irrecuperables": atributo(198),
        "ciclos_cabezal": atributo(193),
        "desgaste_pct": nvme["percentage_used"],
        "errores_medio": nvme["media_errors"],
        "mensajes": v["smartctl"]["messages"].as_array().map(|m| m.iter().filter_map(|x| x["string"].as_str()).collect::<Vec<_>>()),
    })
}

#[cfg(test)]
mod pruebas {
    use super::*;
    #[test]
    fn validaciones() {
        assert!(ruta_valida("/dev/sdb") && ruta_valida("/dev/nvme0n1p2") && ruta_valida("/dev/mmcblk0p1"));
        assert!(!ruta_valida("/dev/../etc") && !ruta_valida("/dev/") && !ruta_valida("/dev/sdb;rm") && !ruta_valida("/dev/mapper/x") && !ruta_valida("sdb"));
        assert!(nombre_montaje_valido("datos-1") && !nombre_montaje_valido("-x") && !nombre_montaje_valido("a/b") && !nombre_montaje_valido(".."));
        assert!(etiqueta_valida("") && etiqueta_valida("DATOS_2") && !etiqueta_valida("con espacio") && !etiqueta_valida("muy-larga-de-mas-17"));
    }
}
