//! `crewdeck equipo`: el agente de equipo (fase 4, M6), lado del equipo. Corre como root (servicio
//! crewdeck-equipo). Cada 30 s manda a Crewdeck el mismo script de medidas que M1 y la lista de contenedores;
//! y recoge órdenes de una lista cerrada: arrancar, reiniciar o detener un contenedor, reiniciar o apagar, instalar Docker.
//! Habla por HTTP con `curl` (el token va por la entrada estándar, nunca en la línea de órdenes).

use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

const CONFIG: &str = "/etc/crewdeck-equipo/config.json";
/// Datos del vigilante (token del bot y chats), cifrados con una clave atada a esta máquina.
const VIGILANTE: &str = "/etc/crewdeck-equipo/vigilante.bin";
const CADA: Duration = Duration::from_secs(30);

fn citar(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r"))
}

/// POST/GET JSON con curl. `token` opcional.
/// Crewdeck con HTTPS (revisión externa, punto 7): (dirección del servidor, huella de su llave `sha256//…`). Lo que va
/// a esa dirección se comprueba contra la huella (certificado propio: no hay autoridad que lo firme).
static FIJADO: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);

fn fijar(servidor: &str, huella: Option<&str>) {
    *FIJADO.lock().unwrap_or_else(|e| e.into_inner()) = huella.filter(|h| huella_valida(h)).map(|h| (servidor.trim_end_matches('/').to_string(), h.to_string()));
}

pub(crate) fn huella_valida(h: &str) -> bool {
    h.strip_prefix("sha256//").is_some_and(|b| b.len() == 44 && b.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=')))
}

pub(crate) async fn http(url: &str, token: Option<&str>, cuerpo: Option<&Value>, segundos: u64) -> Result<Value, String> {
    use tokio::io::AsyncWriteExt;
    let mut conf = format!("url = {}\nsilent\nshow-error\nmax-time = {segundos}\nheader = \"Content-Type: application/json\"\nwrite-out = \"\\n%{{http_code}}\"\n", citar(url));
    if let Some((srv, h)) = FIJADO.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        if srv.starts_with("https://") && (url == srv || url.starts_with(&format!("{srv}/"))) {
            // El certificado es propio: no se comprueba la cadena, sí que la llave sea la de Crewdeck.
            conf.push_str(&format!("insecure\npinnedpubkey = {}\n", citar(&h)));
        }
    }
    if let Some(t) = token {
        conf.push_str(&format!("header = {}\n", citar(&format!("Authorization: Bearer {t}"))));
    }
    if let Some(c) = cuerpo {
        conf.push_str(&format!("data-binary = {}\n", citar(&c.to_string())));
    }
    let mut h = tokio::process::Command::new("curl")
        .args(["-K", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "falta curl".to_string())?;
    if let Some(mut si) = h.stdin.take() {
        si.write_all(conf.as_bytes()).await.map_err(|x| x.to_string())?;
    }
    let o = h.wait_with_output().await.map_err(|x| x.to_string())?;
    let t = String::from_utf8_lossy(&o.stdout);
    let (cuerpo, codigo) = t.rsplit_once('\n').unwrap_or(("", t.as_ref()));
    let v: Value = serde_json::from_str(cuerpo).unwrap_or(Value::Null);
    match codigo.trim() {
        c if c.starts_with('2') => Ok(v),
        "000" | "" => Err(format!("no llego a Crewdeck: {}", String::from_utf8_lossy(&o.stderr).trim())),
        c => Err(format!("{c}: {}", v["error"].as_str().unwrap_or("error"))),
    }
}

fn leer_config() -> Result<(String, String), String> {
    let s = std::fs::read_to_string(CONFIG).map_err(|_| format!("Falta {CONFIG}: vincula primero con «crewdeck-equipo equipo vincular URL CODIGO»"))?;
    let v: Value = serde_json::from_str(&s).map_err(|_| format!("{CONFIG} está dañado"))?;
    let servidor = v["servidor"].as_str().unwrap_or("").trim_end_matches('/').to_string();
    fijar(&servidor, v["huella"].as_str());
    Ok((servidor, v["token"].as_str().unwrap_or("").to_string()))
}

pub fn main(args: &[String]) {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio");
    match args.first().map(String::as_str) {
        Some("vincular") => {
            let (Some(url), Some(codigo)) = (args.get(1), args.get(2)) else {
                eprintln!("Uso: crewdeck equipo vincular https://crewdeck:8080 CODIGO [--huella sha256//…]");
                std::process::exit(2)
            };
            let huella = args.iter().position(|a| a == "--huella").and_then(|i| args.get(i + 1)).map(String::as_str);
            if let Err(m) = rt.block_on(vincular(url, codigo, huella)).map(|_| ()) {
                eprintln!("{m}");
                std::process::exit(1)
            }
        }
        Some("codigo") => crate::emparejar::mostrar_codigo(),
        Some("desconectar") => {
            if let Err(m) = rt.block_on(desconectar()) {
                eprintln!("{m}");
                std::process::exit(1)
            }
            // El servicio vuelve a anunciarse con un código nuevo.
            let _ = std::process::Command::new("systemctl").args(["restart", "crewdeck-equipo"]).status();
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(500));
                if Path::new("/etc/crewdeck-equipo/emparejar.codigo").exists() {
                    break;
                }
            }
            crate::emparejar::mostrar_codigo();
        }
        Some("desinstalar") => {
            if Path::new(CONFIG).exists() {
                if let Err(m) = rt.block_on(desconectar()) {
                    eprintln!("Aviso: {m} (se desinstala igual)");
                }
            }
            let _ = std::process::Command::new("systemctl").args(["disable", "--now", "crewdeck-equipo"]).status();
            let _ = std::fs::remove_file("/etc/systemd/system/crewdeck-equipo.service");
            let _ = std::process::Command::new("systemctl").arg("daemon-reload").status();
            let _ = std::fs::remove_dir_all("/etc/crewdeck-equipo");
            if let Ok(yo) = std::env::current_exe() {
                let _ = std::fs::remove_file(yo);
            }
            println!("Agente de equipo de Crewdeck desinstalado.");
        }
        None => rt.block_on(servir()),
        _ => {
            eprintln!("Uso: crewdeck equipo [vincular URL CODIGO | codigo | desconectar | desinstalar]");
            std::process::exit(2)
        }
    }
}

/// `huella`: la de la llave de Crewdeck (`sha256//…`). Con https y sin huella se fija la que diga Crewdeck al vincular
/// (como la primera vez con SSH).
pub(crate) async fn vincular(url: &str, codigo: &str, huella: Option<&str>) -> Result<Value, String> {
    use std::os::unix::fs::PermissionsExt;
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("La dirección de Crewdeck empieza por http:// o https://".into());
    }
    if huella.is_some_and(|h| !huella_valida(h)) {
        return Err("La huella no es válida (sha256//…)".into());
    }
    let url = url.trim_end_matches('/');
    fijar(url, huella);
    let nombre = sysinfo::System::host_name().unwrap_or_default();
    let v = http(&format!("{url}/api/equipo-agente/vincular"), None, Some(&json!({ "codigo": codigo, "nombre": nombre, "version": crate::VERSION })), 30)
        .await
        .map_err(|m| format!("No se pudo vincular: {m}"))?;
    let token = v["token"].as_str().ok_or("Crewdeck no devolvió el token")?;
    std::fs::create_dir_all("/etc/crewdeck-equipo").map_err(|x| x.to_string())?;
    let _ = std::fs::set_permissions("/etc/crewdeck-equipo", std::fs::Permissions::from_mode(0o700));
    let tmp = format!("{CONFIG}.nuevo");
    let huella = huella.map(String::from).or_else(|| v["huella"].as_str().filter(|h| url.starts_with("https://") && huella_valida(h)).map(String::from));
    std::fs::write(&tmp, json!({ "servidor": url, "token": token, "id": v["id"], "huella": huella }).to_string()).map_err(|x| x.to_string())?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).map_err(|x| x.to_string())?;
    std::fs::rename(&tmp, CONFIG).map_err(|x| x.to_string())?;
    println!("Vinculado como «{}».", v["nombre"].as_str().unwrap_or("?"));
    Ok(v)
}

// ---------- Vigilante (M7) ----------

#[derive(Clone)]
struct Vigilancia {
    v: String,
    token: String,
    chats: Vec<i64>,
    minutos: u64,
    servidor: String,
}

struct EstadoVig {
    datos: Option<Vigilancia>,
    ultimo_ok: std::time::Instant,
    avisado: Option<std::time::Instant>,
}

static VIG: std::sync::Mutex<Option<EstadoVig>> = std::sync::Mutex::new(None);

fn vig<X>(f: impl FnOnce(&mut EstadoVig) -> X) -> X {
    let mut g = VIG.lock().unwrap_or_else(|x| x.into_inner());
    f(g.get_or_insert_with(|| EstadoVig { datos: None, ultimo_ok: std::time::Instant::now(), avisado: None }))
}

/// Clave de disco: el token del agente y el machine-id. Copiar vigilante.bin a otra máquina no sirve.
fn clave_disco(token: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mid = std::fs::read_to_string("/etc/machine-id").or_else(|_| std::fs::read_to_string("/var/lib/dbus/machine-id")).unwrap_or_default();
    Sha256::digest(format!("crewdeck-vigilante-disco:{token}:{}", mid.trim()).as_bytes()).into()
}

fn de_json(v: &str, plano: &[u8]) -> Option<Vigilancia> {
    let j: Value = serde_json::from_slice(plano).ok()?;
    Some(Vigilancia {
        v: v.to_string(),
        token: j["token"].as_str()?.to_string(),
        chats: j["chats"].as_array()?.iter().filter_map(|c| c.as_i64()).collect(),
        minutos: j["minutos"].as_u64().unwrap_or(5).clamp(2, 60),
        servidor: j["servidor"].as_str().unwrap_or("Crewdeck").to_string(),
    })
}

fn cargar_vigilante(token: &str) {
    let Ok(s) = std::fs::read_to_string(VIGILANTE) else { return };
    let Ok(j) = serde_json::from_str::<Value>(&s) else { return };
    let (v, n, c) = (j["v"].as_str().unwrap_or(""), j["nonce"].as_str().unwrap_or(""), j["datos"].as_str().unwrap_or(""));
    if let Some(d) = crate::equipo_agente::abrir(&clave_disco(token), n, c).and_then(|p| de_json(v, &p)) {
        vig(|e| e.datos = Some(d));
    }
}

/// Lo que manda Crewdeck en la respuesta a cada medida: datos nuevos (cifrados) o «no».
fn recibir_vigilante(token: &str, r: &Value) {
    use std::os::unix::fs::PermissionsExt;
    match &r["vigilante"] {
        Value::String(s) if s == "no" => {
            let _ = std::fs::remove_file(VIGILANTE);
            vig(|e| e.datos = None);
        }
        Value::Object(o) => {
            let v = o.get("v").and_then(|x| x.as_str()).unwrap_or("");
            let plano = crate::equipo_agente::abrir(&crate::equipo_agente::clave_transporte(token), o.get("nonce").and_then(|x| x.as_str()).unwrap_or(""), o.get("datos").and_then(|x| x.as_str()).unwrap_or(""));
            let Some(plano) = plano else { return eprintln!("Vigilante: los datos no se pudieron descifrar") };
            let Some(d) = de_json(v, &plano) else { return };
            let (n, c) = crate::equipo_agente::sellar(&clave_disco(token), &plano);
            let tmp = format!("{VIGILANTE}.nuevo");
            if std::fs::write(&tmp, json!({ "v": v, "nonce": n, "datos": c }).to_string()).is_ok() {
                let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
                let _ = std::fs::rename(&tmp, VIGILANTE);
            }
            println!("Vigilante activo: aviso por Telegram si no veo a {} en {} min.", d.servidor, d.minutos);
            vig(|e| e.datos = Some(d));
        }
        _ => {}
    }
}

async fn telegram(t: &str, chat: i64, texto: &str) {
    let base = std::env::var("CREWDECK_TELEGRAM_API").ok().filter(|u| u.starts_with("http")).unwrap_or_else(|| "https://api.telegram.org".into());
    // La URL lleva el token: va por la entrada estándar de curl y nunca se escribe en el registro.
    if http(&format!("{base}/bot{t}/sendMessage"), None, Some(&json!({ "chat_id": chat, "text": texto })), 30).await.is_err() {
        eprintln!("Vigilante: no se pudo avisar por Telegram");
    }
}

/// ¿Llega al equipo de Crewdeck (TCP al puerto)? Para distinguir «Crewdeck caído» de «el equipo no responde».
async fn equipo_responde(url: &str) -> bool {
    let resto = url.split("://").nth(1).unwrap_or("");
    let hostpuerto = resto.split('/').next().unwrap_or("");
    let destino = if hostpuerto.rsplit_once(':').is_some_and(|(_, p)| p.parse::<u16>().is_ok()) { hostpuerto.to_string() } else { format!("{hostpuerto}:80") };
    tokio::time::timeout(Duration::from_secs(3), tokio::net::TcpStream::connect(destino)).await.is_ok_and(|r| r.is_ok())
}

async fn ping_equipo(url: &str) -> bool {
    let host = url.split("://").nth(1).unwrap_or("").split('/').next().unwrap_or("").rsplit_once(':').map(|x| x.0).unwrap_or("").trim_matches(['[', ']']).to_string();
    !host.is_empty() && tokio::process::Command::new("ping").args(["-c", "2", "-W", "2", &host]).output().await.is_ok_and(|o| o.status.success())
}

async fn vigilar(url: String) {
    let nombre = sysinfo::System::host_name().unwrap_or_else(|| "otro equipo".into());
    loop {
        tokio::time::sleep(Duration::from_secs(20)).await;
        let (datos, sin_ver, avisado) = vig(|e| (e.datos.clone(), e.ultimo_ok.elapsed(), e.avisado));
        let Some(d) = datos else { continue };
        match avisado {
            None if sin_ver >= Duration::from_secs(d.minutos * 60) => {
                let causa = if equipo_responde(&url).await {
                    "el equipo está encendido, pero Crewdeck no contesta (¿se detuvo el servicio?)"
                } else if ping_equipo(&url).await {
                    "el equipo responde, pero no el puerto de Crewdeck (¿se detuvo el servicio?)"
                } else {
                    "el equipo no responde: ¿se apagó, se fue la luz o se cayó la red?"
                };
                let texto = format!("Crewdeck ({}) no responde desde hace {} min: {causa}. Te avisa {nombre}.", d.servidor, sin_ver.as_secs() / 60);
                for c in &d.chats {
                    telegram(&d.token, *c, &texto).await;
                }
                vig(|e| e.avisado = Some(std::time::Instant::now()));
            }
            Some(desde) if sin_ver < Duration::from_secs(60) => {
                let texto = format!("Crewdeck ({}) vuelve a responder (estuvo caído unos {} min). Te avisa {nombre}.", d.servidor, desde.elapsed().as_secs() / 60 + d.minutos);
                for c in &d.chats {
                    telegram(&d.token, *c, &texto).await;
                }
                vig(|e| e.avisado = None);
            }
            _ => {}
        }
    }
}

/// Desvincular desde el propio equipo: avisa a Crewdeck y borra la configuración.
async fn desconectar() -> Result<(), String> {
    if euid() != 0 {
        return Err("Ejecútalo con sudo".into());
    }
    let (url, token) = leer_config().map_err(|_| "Este equipo no está vinculado".to_string())?;
    let r = http(&format!("{url}/api/equipo-agente/baja"), Some(&token), Some(&json!({})), 15).await;
    olvidar_vinculo();
    match r {
        Ok(_) => {
            println!("Desconectado de {url}.");
            Ok(())
        }
        Err(m) => Err(format!("Desvinculado aquí, pero no se pudo avisar a {url} ({m}): quítalo también desde su panel")),
    }
}

fn euid() -> u32 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("Uid:").and_then(|v| v.split_whitespace().nth(1)?.parse().ok())))
        .unwrap_or(u32::MAX)
}

fn olvidar_vinculo() {
    let _ = std::fs::remove_file(CONFIG);
    let _ = std::fs::remove_file(VIGILANTE);
    vig(|e| e.datos = None);
}

async fn servir() {
    loop {
        if !Path::new(CONFIG).exists() {
            crate::emparejar::esperar().await;
        }
        let (url, token) = match leer_config() {
            Ok(c) => c,
            Err(m) => {
                eprintln!("{m}");
                tokio::time::sleep(Duration::from_secs(30)).await;
                continue;
            }
        };
        println!("Agente de equipo de Crewdeck {}: hablando con {url}", crate::VERSION);
        cargar_vigilante(&token);
        let (u2, t2) = (url.clone(), token.clone());
        let h1 = tokio::spawn(async move { recoger(&u2, &t2).await });
        let u3 = url.clone();
        let h2 = tokio::spawn(async move { vigilar(u3).await });
        let mut rechazos = 0;
        loop {
            match medir_y_mandar(&url, &token).await {
                Err(m) if m.starts_with("401") => {
                    rechazos += 1;
                    // Tres seguidos: lo quitaron desde Crewdeck. Vuelve a anunciarse para que lo vinculen otra vez.
                    if rechazos >= 3 {
                        eprintln!("Crewdeck ya no reconoce este equipo ({m}): vuelve a esperar a que lo vinculen.");
                        break;
                    }
                }
                Err(m) => {
                    rechazos = 0;
                    eprintln!("{m}")
                }
                Ok(()) => rechazos = 0,
            }
            tokio::time::sleep(CADA).await;
        }
        h1.abort();
        h2.abort();
        olvidar_vinculo();
    }
}

async fn medir_y_mandar(url: &str, token: &str) -> Result<(), String> {
    let o = tokio::process::Command::new("sh").arg("-c").arg(crate::monitoreo::SCRIPT).output().await.map_err(|x| x.to_string())?;
    let salida = String::from_utf8_lossy(&o.stdout).to_string();
    let docker = if Path::new("/var/run/docker.sock").exists() {
        tokio::process::Command::new("docker").args(["ps", "-a", "--no-trunc", "--format", "{{json .}}"]).output().await.ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).to_string())
    } else {
        None
    };
    let v = vig(|e| e.datos.as_ref().map(|d| d.v.clone()).unwrap_or_default());
    let r = http(&format!("{url}/api/equipo-agente/muestra"), Some(token), Some(&json!({ "salida": salida, "docker": docker, "version": crate::VERSION, "vigilante_v": v })), 30).await?;
    vig(|e| e.ultimo_ok = std::time::Instant::now());
    recibir_vigilante(token, &r);
    Ok(())
}

async fn recoger(url: &str, token: &str) {
    loop {
        match http(&format!("{url}/api/equipo-agente/ordenes"), Some(token), None, 120).await {
            Ok(v) => {
                for o in v["ordenes"].as_array().cloned().unwrap_or_default() {
                    let (ok, salida) = cumplir(o["accion"].as_str().unwrap_or(""), o["objetivo"].as_str().unwrap_or("")).await;
                    let _ = http(&format!("{url}/api/equipo-agente/resultado"), Some(token), Some(&json!({ "id": o["id"], "ok": ok, "salida": salida })), 30).await;
                }
            }
            Err(_) => tokio::time::sleep(Duration::from_secs(15)).await,
        }
    }
}

/// La lista cerrada de órdenes.
async fn cumplir(accion: &str, objetivo: &str) -> (bool, String) {
    let orden: Vec<String> = match accion {
        "docker_arrancar" | "docker_reiniciar" | "docker_detener" if crate::docker_equipos::nombre_valido(objetivo) => {
            let v = match accion {
                "docker_arrancar" => "start",
                "docker_reiniciar" => "restart",
                _ => "stop",
            };
            vec!["docker".into(), v.into(), objetivo.into()]
        }
        // Con unos segundos de margen para que el resultado llegue a Crewdeck.
        "reiniciar" => vec!["systemd-run".into(), "--on-active=3".into(), "systemctl".into(), "reboot".into()],
        "apagar" => vec!["systemd-run".into(), "--on-active=3".into(), "systemctl".into(), "poweroff".into()],
        // DISENO §5.35: el guion fijo que lleva el binario. De fuera solo llegan la variante (lista cerrada) y, si el
        // agente es ayudante de un equipo por SSH, la cuenta de Crewdeck en este equipo (validada) para el grupo docker.
        "instalar_docker" => {
            let (variante, usuario) = objetivo.split_once(' ').unwrap_or((objetivo, ""));
            if !crate::equipos::variante_docker_valida(variante) || (!usuario.is_empty() && !crate::equipos::usuario_valido(usuario)) {
                return (false, format!("orden no permitida: {accion}"));
            }
            vec!["sh".into(), "-c".into(), crate::equipos::GUION_DOCKER.into(), "crewdeck".into(), usuario.into(), variante.into()]
        }
        _ => return (false, format!("orden no permitida: {accion}")),
    };
    let segundos = if accion == "instalar_docker" { 1400 } else { 90 };
    match tokio::time::timeout(Duration::from_secs(segundos), tokio::process::Command::new(&orden[0]).args(&orden[1..]).output()).await {
        Ok(Ok(o)) if o.status.success() => (true, String::from_utf8_lossy(&o.stdout).trim().to_string()),
        Ok(Ok(o)) => (false, String::from_utf8_lossy(&o.stderr).trim().lines().last().unwrap_or("falló").to_string()),
        Ok(Err(x)) => (false, x.to_string()),
        Err(_) => (false, "tardó demasiado".into()),
    }
}
