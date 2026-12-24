//! Encargo 68a: Tailscale en el servidor (decisión del proyecto, 2026-12-21: la VPN de Crewdeck y Tailscale, que elija el
//! usuario; contrato en PLAN-FASE7 §68). Entrar desde fuera sin abrir puertos, con la cuenta de Tailscale de la persona.
//!
//! Reparto de confianza:
//! - **Root** (botón común, `instalar.rs`, componente `tailscale`): añade el repositorio oficial firmado
//!   (pkgs.tailscale.com, según `/etc/os-release`), instala el paquete, enciende `tailscaled`, activa el reenvío de
//!   paquetes (para dar acceso a la red de casa) y deja al usuario `crewdeck` como **operador**. No lee nada del núcleo.
//! - **El núcleo** (usuario crewdeck, operador): `tailscale status --json`, `up`, `down` y `logout`. Los argumentos
//!   son fijos o calculados aquí (nombre del equipo limpio y la subred de casa validada), nunca texto de la persona.
//! - **Dos modos, que elige la persona al conectar** (decisión del proyecto, 2026-12-21):
//!   - «Sencillo»: lo de arriba; `crewdeck` es operador.
//!   - «Más cerrado»: sin operador (`tailscale set --operator=`). Root hace `up`, `down` y `logout` con la lista
//!     cerrada `tailscale_up|down|logout|modo` del ayudante, sin argumentos libres: el único dato es si se da acceso a la
//!     red de casa (sí/no), y la subred la calcula root. Root lee el enlace de inicio de sesión de la salida de `up`.
//!     El núcleo sigue leyendo `status --json` (no hace falta ser operador para eso).
//!
//! El inicio de sesión no pide terminal: `tailscale up` espera en segundo plano y el panel muestra el enlace
//! (`AuthURL` de `status --json`) con su QR. La ruta de la red de casa se aprueba en la consola de Tailscale.
//! Para las pruebas: `CREWDECK_TAILSCALE_BIN` sustituye a `tailscale`.

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

pub(crate) const LLAVE: &str = "/usr/share/keyrings/tailscale-archive-keyring.gpg";
pub(crate) const LISTA: &str = "/etc/apt/sources.list.d/tailscale.list";
const SYSCTL: &str = "/etc/sysctl.d/99-crewdeck-tailscale.conf";
const TEXTO_SYSCTL: &str = "# Crewdeck: Tailscale da acceso a la red de casa (subnet router).\nnet.ipv4.ip_forward = 1\n";
pub(crate) const CONSOLA: &str = "https://login.tailscale.com/admin/machines";
const AJUSTE: &str = "tailscale";

// ---------- Lado root ----------

/// (distribución, nombre clave) para el repositorio de Tailscale, desde `/etc/os-release`. Solo Debian y Ubuntu
/// (o derivadas que lo digan en ID_LIKE con su UBUNTU_CODENAME o VERSION_CODENAME).
pub(crate) fn distro(os_release: &str) -> Option<(String, String)> {
    let campo = |k: &str| os_release.lines().find_map(|l| l.strip_prefix(&format!("{k}="))).map(|v| v.trim().trim_matches('"').to_string());
    let id = campo("ID").unwrap_or_default();
    let like = campo("ID_LIKE").unwrap_or_default();
    let (d, cod) = if id == "ubuntu" || id == "debian" {
        (id.clone(), campo("VERSION_CODENAME"))
    } else if like.split_whitespace().any(|x| x == "ubuntu") {
        ("ubuntu".into(), campo("UBUNTU_CODENAME").or_else(|| campo("VERSION_CODENAME")))
    } else if like.split_whitespace().any(|x| x == "debian") {
        ("debian".into(), campo("DEBIAN_CODENAME").or_else(|| campo("VERSION_CODENAME")))
    } else {
        return None;
    };
    let cod = cod?;
    (!cod.is_empty() && cod.len() <= 20 && cod.chars().all(|c| c.is_ascii_lowercase())).then_some((d, cod))
}

fn escribir(f: &str, texto: &str, modo: u32) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = format!("{f}.tmp");
    let mut a = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(modo).open(&tmp).map_err(|e| e.to_string())?;
    a.write_all(texto.as_bytes()).map_err(|e| e.to_string())?;
    drop(a);
    std::fs::rename(&tmp, f).map_err(|e| e.to_string())
}

pub(crate) fn instalar_root() -> Result<(), String> {
    let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let (d, cod) = distro(&os).ok_or("Tailscale se instala desde Crewdeck solo en Debian o Ubuntu (y sus derivadas)")?;
    crate::ayudante::orden("curl", &["-fsSL", "--max-time", "60", "--proto", "=https", "-o", LLAVE, &format!("https://pkgs.tailscale.com/stable/{d}/{cod}.noarmor.gpg")], None)
        .map_err(|m| format!("No se pudo bajar la llave de Tailscale: {m}"))?;
    escribir(LISTA, &format!("deb [signed-by={LLAVE}] https://pkgs.tailscale.com/stable/{d} {cod} main\n"), 0o644)?;
    crate::instalar::apt("tailscale")?;
    escribir(SYSCTL, TEXTO_SYSCTL, 0o644)?;
    let _ = crate::ayudante::orden("sysctl", &["-q", "-p", SYSCTL], None);
    crate::ayudante::orden("systemctl", &["enable", "--now", "tailscaled"], None)?;
    // tailscaled tarda un momento en abrir su socket.
    let mut ultimo = String::new();
    for _ in 0..20 {
        match crate::ayudante::orden("tailscale", &["set", "--operator=crewdeck"], None) {
            Ok(_) => return Ok(()),
            Err(m) => ultimo = m,
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(format!("Tailscale quedó instalado, pero no se pudo dar permiso a Crewdeck: {ultimo}"))
}

/// El enlace de inicio de sesión que imprime `tailscale up` (solo de login.tailscale.com, sin espacios ni comillas).
pub(crate) fn enlace_de_salida(linea: &str) -> Option<String> {
    let i = linea.find("https://login.tailscale.com/")?;
    let u: String = linea[i..].chars().take_while(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\'' | '<' | '>' | '\\')).collect();
    (u.len() > 28 && u.len() <= 200).then_some(u)
}

/// Acciones de root del modo «Más cerrado». Lista cerrada: `red_casa` (sí/no) y `modo` (dos valores) son los únicos datos.
pub(crate) fn atender_root(accion: &str, a: &Value) -> Result<Value, String> {
    let ts = |args: &[&str]| crate::ayudante::orden("tailscale", args, None);
    match accion {
        "tailscale_modo" => match a["modo"].as_str() {
            // Volver a «Sencillo» cierra antes la sesión: así un núcleo comprometido no recupera el permiso de operador
            // con Tailscale ya conectado (la persona tiene que volver a entrar con el enlace).
            Some("sencillo") => {
                let _ = ts(&["logout"]);
                ts(&["set", "--operator=crewdeck"]).map(|_| json!({ "sesion_cerrada": true }))
            }
            Some("cerrado") => ts(&["set", "--operator="]).map(|_| json!({})),
            _ => Err("Modo no válido".into()),
        },
        "tailscale_down" => ts(&["down"]).map(|_| json!({})),
        "tailscale_logout" => ts(&["logout"]).map(|_| json!({})),
        "tailscale_up" => {
            let red_casa = a["red_casa"].as_bool().ok_or("Falta red_casa")?;
            ts(&["set", "--operator="])?;
            let subred = if red_casa {
                let r = crate::ayudante::orden("ip", &["-j", "-4", "route"], None)?;
                Some(subred_de(&r).ok_or("No se encontró la red de casa para darle acceso: conéctate sin ella")?)
            } else {
                None
            };
            let args = args_up(&crate::sistema::nombre_equipo(), subred.as_deref());
            let mut h = std::process::Command::new("tailscale")
                .args(&args)
                .env_clear()
                .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
                .env("LANG", "C")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .map_err(|e| format!("No se pudo lanzar tailscale: {e}"))?;
            // `up` imprime el enlace en stderr y sigue esperando (hasta 600 s) a que la persona inicie sesión:
            // un hilo lee la salida y otro espera al proceso; el ayudante responde en cuanto hay enlace (o a los 15 s).
            let (tx, rx) = std::sync::mpsc::channel::<String>();
            for flujo in [h.stdout.take().map(|x| Box::new(x) as Box<dyn std::io::Read + Send>), h.stderr.take().map(|x| Box::new(x) as Box<dyn std::io::Read + Send>)].into_iter().flatten() {
                let tx = tx.clone();
                std::thread::spawn(move || {
                    use std::io::BufRead;
                    for l in std::io::BufReader::new(flujo).lines().map_while(Result::ok) {
                        let _ = tx.send(l);
                    }
                });
            }
            drop(tx);
            let (txf, rxf) = std::sync::mpsc::channel::<bool>();
            std::thread::spawn(move || {
                let _ = txf.send(h.wait().map(|s| s.success()).unwrap_or(false));
            });
            let limite = std::time::Instant::now() + Duration::from_secs(15);
            let mut ultima = String::new();
            loop {
                let falta = limite.saturating_duration_since(std::time::Instant::now());
                if falta.is_zero() {
                    break;
                }
                match rx.recv_timeout(falta.min(Duration::from_millis(200))) {
                    Ok(l) => {
                        if let Some(u) = enlace_de_salida(&l) {
                            return Ok(json!({ "enlace": u, "subred": subred }));
                        }
                        if !l.trim().is_empty() {
                            ultima = l;
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(_) => {}
                }
                if let Ok(bien) = rxf.try_recv() {
                    if !bien {
                        return Err(format!("Tailscale no se conectó: {}", motivo(&ultima)));
                    }
                    return Ok(json!({ "enlace": null, "subred": subred }));
                }
            }
            Ok(json!({ "enlace": null, "subred": subred }))
        }
        _ => Err("Acción desconocida".into()),
    }
}

// ---------- Lado del núcleo ----------

fn bin() -> String {
    std::env::var("CREWDECK_TAILSCALE_BIN").unwrap_or_else(|_| "tailscale".into())
}

async fn correr(args: &[&str], segundos: u64) -> Option<(i32, String)> {
    let mut c = tokio::process::Command::new(bin());
    c.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let h = c.spawn().ok()?;
    match tokio::time::timeout(Duration::from_secs(segundos), h.wait_with_output()).await {
        Ok(Ok(o)) => Some((o.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))),
        _ => Some((-1, format!("tardó más de {segundos} s"))),
    }
}

fn motivo(s: &str) -> String {
    s.lines().map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or("sin detalle").chars().take(300).collect()
}

/// La subred IPv4 privada de la red de casa: la ruta del kernel por la interfaz de la ruta por defecto (salida de `ip -j route`).
pub(crate) fn subred_de(rutas_json: &str) -> Option<String> {
    let rutas: Vec<Value> = serde_json::from_str(rutas_json).ok()?;
    let def = rutas.iter().find(|r| r["dst"] == "default")?;
    let dev = def["dev"].as_str()?;
    rutas.iter().filter(|r| r["dev"] == dev && r["dst"] != "default").filter_map(|r| r["dst"].as_str()).find_map(|d| {
        let (ip, pref) = d.split_once('/')?;
        let ip: Ipv4Addr = ip.parse().ok()?;
        let pref: u8 = pref.parse().ok()?;
        (ip.is_private() && (8..=30).contains(&pref)).then(|| format!("{ip}/{pref}"))
    })
}

async fn subred_casa() -> Option<String> {
    let o = tokio::process::Command::new("ip").args(["-j", "-4", "route"]).output().await.ok()?;
    subred_de(&String::from_utf8_lossy(&o.stdout))
}

/// El nombre con el que el servidor aparece en Tailscale: el del equipo, en minúsculas, letras, números y guiones.
pub(crate) fn nombre_limpio(n: &str) -> String {
    let mut s: String = n.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    while s.contains("--") {
        s = s.replace("--", "-");
    }
    let s: String = s.trim_matches('-').chars().take(63).collect();
    let s = s.trim_end_matches('-').to_string();
    if s.is_empty() {
        "crewdeck".into()
    } else {
        s
    }
}

/// Los argumentos de `tailscale up`: siempre los mismos más la subred, si se da acceso a la red de casa.
/// (Modo «Sencillo»: el núcleo añade `--operator=crewdeck`, porque `--reset` dejaría el operador vacío.)
pub(crate) fn args_up(nombre: &str, subred: Option<&str>) -> Vec<String> {
    let mut v = vec!["up".to_string(), "--reset".into(), "--accept-dns=false".into(), "--accept-routes=false".into(), format!("--hostname={}", nombre_limpio(nombre)), "--timeout=600s".into()];
    if let Some(s) = subred {
        v.push(format!("--advertise-routes={s}"));
    }
    v
}

/// De `tailscale status --json` a lo que muestra el panel.
pub(crate) fn vista(st: &Value, subred: Option<&str>) -> Value {
    let b = st["BackendState"].as_str().unwrap_or("");
    let url = st["AuthURL"].as_str().filter(|u| u.starts_with("https://")).map(String::from);
    let estado = match b {
        "Running" => "conectado",
        "NeedsLogin" if url.is_some() => "inicia-sesion",
        "NeedsLogin" | "NoState" => "sin-sesion",
        "NeedsMachineAuth" => "esperando-aprobacion",
        "Stopped" => "apagado",
        "Starting" => "conectando",
        _ => "parado",
    };
    let yo = &st["Self"];
    let ips: Vec<String> = yo["TailscaleIPs"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    let primarias: Vec<&str> = yo["PrimaryRoutes"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
    let en_linea = st["Peer"].as_object().map(|p| p.values().filter(|x| x["Online"] == true).count()).unwrap_or(0);
    let qr = url.as_deref().map(crate::totp::qr_svg);
    json!({
        "estado": estado,
        "enlace": url, "qr": qr,
        "ip": ips.iter().find(|i| i.contains('.')), "ipv6": ips.iter().find(|i| i.contains(':')),
        "nombre": yo["HostName"], "dns": yo["DNSName"].as_str().map(|d| d.trim_end_matches('.')),
        "red": st["CurrentTailnet"]["Name"],
        "subred": subred, "ruta_aprobada": subred.is_some_and(|s| primarias.contains(&s)),
        "en_linea": en_linea, "consola": CONSOLA,
    })
}

fn guardado(e: &Estado) -> Value {
    e.0.datos.ajuste(AJUSTE).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(json!({}))
}

/// «sencillo» (crewdeck operador, lo de siempre) o «cerrado» (root hace up/down/logout).
fn modo_guardado(e: &Estado) -> &'static str {
    if guardado(e)["modo"] == "cerrado" {
        "cerrado"
    } else {
        "sencillo"
    }
}

/// En el modo «Más cerrado», el enlace de inicio de sesión que root leyó de `tailscale up` (por si `status` no lo da).
static ENLACE_ROOT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// `down` o `logout`: el núcleo como operador, o root en el modo «Más cerrado».
async fn orden_simple(e: &Estado, orden: &str, segundos: u64) -> R<()> {
    if modo_guardado(e) == "cerrado" {
        crate::ayudante::pedir(&format!("tailscale_{orden}"), json!({}), Duration::from_secs(segundos + 5)).await.map(|_| ()).map_err(|m| error(StatusCode::BAD_GATEWAY, &m))
    } else {
        let (c, salida) = correr(&[orden], segundos).await.ok_or_else(|| error(StatusCode::CONFLICT, "Tailscale no está instalado"))?;
        if c != 0 {
            return Err(error(StatusCode::BAD_GATEWAY, &motivo(&salida)));
        }
        Ok(())
    }
}

async fn leer_estado(e: &Estado) -> Value {
    let sub = guardado(e)["subred"].as_str().map(String::from);
    match correr(&["status", "--json"], 10).await {
        None => json!({ "instalado": false, "estado": "no" }),
        Some((_, salida)) => match serde_json::from_str::<Value>(salida.trim()) {
            Ok(mut st) if st.get("BackendState").is_some() => {
                {
                    let mut g = ENLACE_ROOT.lock().unwrap_or_else(|p| p.into_inner());
                    if st["BackendState"] != "NeedsLogin" {
                        *g = None;
                    } else if st["AuthURL"].as_str().unwrap_or("").is_empty() {
                        if let Some(u) = g.clone() {
                            st["AuthURL"] = json!(u);
                        }
                    }
                }
                let mut v = vista(&st, sub.as_deref());
                v["instalado"] = json!(true);
                v
            }
            _ => json!({ "instalado": true, "estado": "parado", "error": motivo(&salida) }),
        },
    }
}

/// GET /api/tailscale
pub async fn ver(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let mut v = leer_estado(&e).await;
    v["subred_casa"] = json!(subred_casa().await);
    v["modo"] = json!(modo_guardado(&e));
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct Conectar {
    // Anunciar la red de casa a la tailnet solo si se elige (y luego se aprueba en la consola de Tailscale).
    #[serde(default)]
    red_casa: bool,
    // «sencillo» o «cerrado»; si no viene, el que ya estaba.
    #[serde(default)]
    modo: Option<String>,
    #[serde(default)]
    mi_contrasena: String,
}

/// POST /api/tailscale/conectar → 202; `tailscale up` espera en segundo plano a que la persona inicie sesión.
pub async fn conectar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Conectar>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let v = leer_estado(&e).await;
    if v["instalado"] != true {
        return Err(error(StatusCode::CONFLICT, "Tailscale no está instalado"));
    }
    if v["estado"] == "parado" {
        return Err(error(StatusCode::BAD_GATEWAY, &format!("Tailscale no responde: {}", v["error"].as_str().unwrap_or("¿está encendido tailscaled?"))));
    }
    let antes = modo_guardado(&e);
    let modo = match p.modo.as_deref() {
        None => antes,
        Some("sencillo") => "sencillo",
        Some("cerrado") => "cerrado",
        Some(_) => return Err(error(StatusCode::BAD_REQUEST, "Modo no válido")),
    };
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    if modo == "cerrado" {
        // Root quita el operador, calcula la subred y lanza `up`; aquí solo se dice si se da acceso a la red de casa.
        let r = crate::ayudante::pedir("tailscale_up", json!({ "red_casa": p.red_casa }), Duration::from_secs(40)).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
        let subred = r["subred"].as_str().map(String::from);
        *ENLACE_ROOT.lock().unwrap_or_else(|p| p.into_inner()) = r["enlace"].as_str().and_then(enlace_de_salida);
        let _ = e.0.datos.poner_ajuste(AJUSTE, &json!({ "subred": subred, "modo": modo }).to_string());
        crate::bitacora::anotar(&e, "sistema", &format!("{} empezó a conectar Tailscale en modo «Más cerrado»{}", yo.usuario, subred.as_deref().map(|s| format!(" con acceso a la red de casa ({s})")).unwrap_or_default()), json!({ "ruta": "red" }));
        return Ok((StatusCode::ACCEPTED, Json(json!({ "estado": "conectando", "subred": subred, "modo": modo }))));
    }
    if antes == "cerrado" {
        // Volver a «Sencillo»: root devuelve el permiso de operador a crewdeck.
        crate::ayudante::pedir("tailscale_modo", json!({ "modo": "sencillo" }), Duration::from_secs(20)).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &format!("No se pudo volver al modo sencillo: {m}")))?;
    }
    let subred = if p.red_casa { Some(subred_casa().await.ok_or_else(|| error(StatusCode::CONFLICT, "No se encontró la red de casa para darle acceso: conéctate sin ella"))?) } else { None };
    let _ = e.0.datos.poner_ajuste(AJUSTE, &json!({ "subred": subred, "modo": modo }).to_string());
    let mut args = args_up(&crate::sistema::nombre_equipo(), subred.as_deref());
    args.push("--operator=crewdeck".into());
    let e2 = e.clone();
    tokio::spawn(async move {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        if let Some((c, salida)) = correr(&a, 620).await {
            if c != 0 {
                crate::bitacora::anotar(&e2, "sistema", &format!("Tailscale no se conectó: {}", motivo(&salida)), json!({ "ruta": "red" }));
            } else {
                crate::bitacora::anotar(&e2, "sistema", "Tailscale conectado", json!({ "ruta": "red" }));
            }
        }
    });
    crate::bitacora::anotar(&e, "sistema", &format!("{} empezó a conectar Tailscale{}", yo.usuario, subred.as_deref().map(|s| format!(" con acceso a la red de casa ({s})")).unwrap_or_default()), json!({ "ruta": "red" }));
    Ok((StatusCode::ACCEPTED, Json(json!({ "estado": "conectando", "subred": subred, "modo": modo }))))
}

/// POST /api/tailscale/desconectar
pub async fn desconectar(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    orden_simple(&e, "down", 20).await.map_err(|x| error(x.0, &format!("No se pudo desconectar: {}", x.1)))?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} desconectó Tailscale", yo.usuario), json!({ "ruta": "red" }));
    Ok(Json(leer_estado(&e).await))
}

#[derive(Deserialize)]
pub struct Salir {
    #[serde(default)]
    mi_contrasena: String,
}

/// POST /api/tailscale/cerrar-sesion: el servidor sale de la red de Tailscale (hay que volver a iniciar sesión).
pub async fn cerrar_sesion(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Salir>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    orden_simple(&e, "logout", 30).await.map_err(|x| error(x.0, &format!("No se pudo cerrar la sesión: {}", x.1)))?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} cerró la sesión de Tailscale en este servidor", yo.usuario), json!({ "ruta": "red" }));
    Ok(Json(leer_estado(&e).await))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn distribuciones() {
        assert_eq!(distro("ID=debian\nVERSION_CODENAME=bookworm\n"), Some(("debian".into(), "bookworm".into())));
        assert_eq!(distro("NAME=\"Ubuntu\"\nID=ubuntu\nVERSION_CODENAME=noble\n"), Some(("ubuntu".into(), "noble".into())));
        assert_eq!(distro("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\nVERSION_CODENAME=wilma\nUBUNTU_CODENAME=noble\n"), Some(("ubuntu".into(), "noble".into())));
        assert_eq!(distro("ID=raspbian\nID_LIKE=debian\nVERSION_CODENAME=bookworm\n"), Some(("debian".into(), "bookworm".into())));
        assert_eq!(distro("ID=fedora\nVERSION_CODENAME=\n"), None);
        assert_eq!(distro("ID=debian\nVERSION_CODENAME=book;worm\n"), None);
        assert_eq!(distro("ID=debian\n"), None);
    }

    #[test]
    fn subred_y_nombre() {
        let r = r#"[{"dst":"default","gateway":"192.168.0.1","dev":"enp1s0","prefsrc":"192.168.0.10"},
                    {"dst":"172.17.0.0/16","dev":"docker0","prefsrc":"172.17.0.1"},
                    {"dst":"192.168.0.0/24","dev":"enp1s0","protocol":"kernel","scope":"link","prefsrc":"192.168.0.10"}]"#;
        assert_eq!(subred_de(r).as_deref(), Some("192.168.0.0/24"));
        assert_eq!(subred_de(r#"[{"dst":"default","dev":"eth0"},{"dst":"8.8.0.0/16","dev":"eth0"}]"#), None);
        assert_eq!(subred_de("[]"), None);
        assert_eq!(nombre_limpio("Servidor de Lucas"), "servidor-de-lucas");
        assert_eq!(nombre_limpio("--ñu  pc--"), "u-pc");
        assert_eq!(nombre_limpio("¡¡!!"), "crewdeck");
        assert_eq!(nombre_limpio(&"a".repeat(80)).len(), 63);
        let a = args_up("Casa", Some("192.168.0.0/24"));
        assert_eq!(a, vec!["up", "--reset", "--accept-dns=false", "--accept-routes=false", "--hostname=casa", "--timeout=600s", "--advertise-routes=192.168.0.0/24"]);
        assert!(!args_up("Casa", None).iter().any(|x| x.starts_with("--advertise")));
    }

    #[test]
    fn enlace_de_up() {
        let l = "To authenticate, visit:\n";
        assert_eq!(enlace_de_salida(l), None);
        assert_eq!(enlace_de_salida("\thttps://login.tailscale.com/a/1a2b3c4d5e6f").as_deref(), Some("https://login.tailscale.com/a/1a2b3c4d5e6f"));
        assert_eq!(enlace_de_salida("ve a https://login.tailscale.com/a/abc\" onclick=x").as_deref(), Some("https://login.tailscale.com/a/abc"));
        assert_eq!(enlace_de_salida("https://login.tailscale.com.malo.net/a/x"), None);
        assert_eq!(enlace_de_salida("https://evil.example/https://login.tailscale.com/"), None);
        assert_eq!(enlace_de_salida(&format!("https://login.tailscale.com/a/{}", "x".repeat(300))), None);
        assert!(atender_root("tailscale_modo", &json!({ "modo": "--operator=root" })).is_err());
        assert!(atender_root("tailscale_up", &json!({ "red_casa": "192.168.0.0/24" })).is_err());
        assert!(atender_root("tailscale_otra", &json!({})).is_err());
    }

    #[test]
    fn estados() {
        let v = vista(&json!({ "BackendState": "NeedsLogin", "AuthURL": "https://login.tailscale.com/a/abc123" }), None);
        assert_eq!(v["estado"], "inicia-sesion");
        assert!(v["qr"].as_str().unwrap().contains("<svg"));
        assert_eq!(vista(&json!({ "BackendState": "NeedsLogin", "AuthURL": "javascript:x" }), None)["estado"], "sin-sesion");
        let st = json!({ "BackendState": "Running", "Self": { "HostName": "casa", "DNSName": "casa.tail1234.ts.net.", "TailscaleIPs": ["100.101.102.103", "fd7a:115c:a1e0::1"], "PrimaryRoutes": ["192.168.0.0/24"] },
            "CurrentTailnet": { "Name": "lucas@ejemplo.com" }, "Peer": { "a": { "Online": true }, "b": { "Online": false } } });
        let v = vista(&st, Some("192.168.0.0/24"));
        assert_eq!((v["estado"].as_str(), v["ip"].as_str(), v["dns"].as_str(), v["en_linea"].as_u64()), (Some("conectado"), Some("100.101.102.103"), Some("casa.tail1234.ts.net"), Some(1)));
        assert_eq!(v["ruta_aprobada"], true);
        assert_eq!(vista(&st, Some("10.0.0.0/24"))["ruta_aprobada"], false);
        assert_eq!(vista(&json!({ "BackendState": "Stopped" }), None)["estado"], "apagado");
        assert_eq!(vista(&json!({ "BackendState": "NeedsMachineAuth" }), None)["estado"], "esperando-aprobacion");
    }
}
