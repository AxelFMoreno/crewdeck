//! Salida a internet de los agentes (revisión externa 2026-12, punto 1).
//!
//! Los contenedores de los agentes van en la red `crewdeck-agentes`, creada con `--internal`: no tienen salida, ni
//! siquiera DNS hacia fuera. Lo único que alcanzan es el proxy `crewdeck-salida` (este mismo binario, `crewdeck
//! salida`), que está en las dos redes y solo deja pasar a los sitios de la lista:
//! - los de los motores (sus APIs y sus cuentas),
//! - los que añade el usuario en Agentes → Salida a internet,
//! - los Ollama de la red de casa vinculados a OpenCode (con su puerto exacto).
//!
//! Lo demás se rechaza con un 403 que el agente puede leer y se anota, para que el usuario lo permita si hace falta.
//! Con un nombre (sin puerto) solo se abre el 443 y nunca hacia direcciones privadas: así una lista de nombres no
//! sirve para llegar a la red de casa (ni con un DNS que apunte a 192.168.x). Una entrada `host:puerto` sí puede ser
//! privada: es para un Ollama de casa.
//!
//! Un agente con «Internet libre» (Agentes → el agente) va en la red normal de Docker, como antes.
//!
//! **Por agente** (apps de la casa, «Dar acceso a los agentes»): cada agente lleva en su `HTTPS_PROXY` un usuario y
//! una contraseña propios (`http://a<id>:<token>@crewdeck-salida:3128`). El proxy no guarda el token: la lista trae
//! líneas `@<sha256 del token> host:puerto` que solo valen para quien lo presenta en `Proxy-Authorization`. El token
//! sale de un secreto del núcleo, así que no hay que guardarlo por agente. Límite: el token lo ve el propio agente; si
//! se lo diera a otro agente, ese otro también llegaría a esas apps (nunca a nada que no esté en la lista).
//!
//! Límite conocido: un sitio permitido sigue siendo un camino. Con la API de un motor y una clave ajena se podría
//! sacar algo; eso no lo para ningún proxy que no abra el TLS.

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

pub const RED: &str = "crewdeck-agentes";
pub const CONTENEDOR: &str = "crewdeck-salida";
pub const PUERTO: u16 = 3128;
/// Lo que nunca pasa por el proxy (Ollama de este servidor va en la misma red).
pub const SIN_PROXY: &str = "localhost,127.0.0.1,::1,crewdeck-ollama";
const AJUSTE_EXTRAS: &str = "salida_extras";
const AJUSTE_LIBRES: &str = "agentes_internet_libre";
const AJUSTE_SECRETO: &str = "salida_secreto";
const HOST_PROXY: &str = "crewdeck-salida:3128";

/// Sitios de cada motor: sus APIs y el inicio de sesión de su cuenta.
pub const MOTORES: &[(&str, &[&str])] = &[
    ("claude", &["api.anthropic.com", "*.anthropic.com", "claude.ai", "*.claude.ai", "claude.com", "*.claude.com"]),
    ("gemini", &["*.googleapis.com", "accounts.google.com", "aistudio.google.com"]),
    ("antigravity", &["antigravity.google", "*.antigravity.google", "*.googleapis.com", "accounts.google.com"]),
    // Muse Code: la Meta Model API, el inicio de sesión de Meta y su descarga (lookaside), por si el CLI se pone al día.
    // Claude Code con DeepSeek (su API compatible con Anthropic). El de la IA local sale por la lista de Ollamas.
    ("deepseek", &["api.deepseek.com"]),
    ("muse", &["api.meta.ai", "*.meta.ai", "auth.meta.com", "lookaside.facebook.com"]),
    ("codex", &["api.openai.com", "auth.openai.com", "*.openai.com", "chatgpt.com", "*.chatgpt.com"]),
    ("opencode", &["opencode.ai", "*.opencode.ai", "models.dev", "openrouter.ai", "api.anthropic.com", "api.openai.com", "generativelanguage.googleapis.com", "api.deepseek.com", "api.meta.ai"]),
];

// ---------- Reglas ----------

#[derive(Debug, Clone, PartialEq)]
pub enum Regla {
    /// `ejemplo.com`: ese nombre, puerto 443, solo direcciones públicas.
    Nombre(String),
    /// `*.ejemplo.com`: cualquier subdominio (no el propio ejemplo.com), puerto 443, solo direcciones públicas.
    Sufijo(String),
    /// `192.168.0.50:11434` o `ollama.casa:11434`: ese host y ese puerto, también privado (y también HTTP sin TLS).
    Exacto(String, u16),
}

/// Valida y normaliza una entrada de la lista (None si no vale).
pub fn regla(linea: &str) -> Option<Regla> {
    let l = linea.trim().trim_end_matches('.').to_ascii_lowercase();
    let l = l.strip_prefix("https://").or_else(|| l.strip_prefix("http://")).unwrap_or(&l).trim_end_matches('/').to_string();
    if l.is_empty() || l.len() > 253 {
        return None;
    }
    if let Some(s) = l.strip_prefix("*.") {
        return nombre_valido(s).then(|| Regla::Sufijo(s.to_string()));
    }
    let (host, puerto) = separar_host_puerto(&l)?;
    match puerto {
        Some(p) if p > 0 => (nombre_valido(&host) || host.parse::<IpAddr>().is_ok()).then_some(Regla::Exacto(host, p)),
        Some(_) => None,
        None => (nombre_valido(&host) || host.parse::<IpAddr>().is_ok()).then_some(Regla::Nombre(host)),
    }
}

fn nombre_valido(s: &str) -> bool {
    // Al menos un punto: un nombre suelto («router», «nas») es casi siempre algo de casa.
    s.contains('.') && s.split('.').all(|p| !p.is_empty() && p.len() <= 63 && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !p.starts_with('-') && !p.ends_with('-'))
}

/// `host`, `host:puerto`, `[v6]` o `[v6]:puerto`.
fn separar_host_puerto(s: &str) -> Option<(String, Option<u16>)> {
    if let Some(r) = s.strip_prefix('[') {
        let (h, resto) = r.split_once(']')?;
        h.parse::<std::net::Ipv6Addr>().ok()?;
        return match resto {
            "" => Some((h.to_string(), None)),
            _ => Some((h.to_string(), Some(resto.strip_prefix(':')?.parse().ok()?))),
        };
    }
    if s.parse::<std::net::Ipv6Addr>().is_ok() {
        return Some((s.to_string(), None));
    }
    match s.rsplit_once(':') {
        Some((h, p)) => Some((h.to_string(), Some(p.parse().ok()?))),
        None => Some((s.to_string(), None)),
    }
}

pub fn leer_reglas(texto: &str) -> Vec<Regla> {
    texto.lines().filter(|l| !l.trim_start().starts_with('#') && !l.trim_start().starts_with('@')).filter_map(regla).collect()
}

/// Las líneas `@<huella> host:puerto`: huella del token del agente → sus reglas propias.
pub fn leer_por_agente(texto: &str) -> std::collections::HashMap<String, Vec<Regla>> {
    let mut m: std::collections::HashMap<String, Vec<Regla>> = Default::default();
    for l in texto.lines() {
        let Some(r) = l.trim().strip_prefix('@') else { continue };
        let Some((h, e)) = r.split_once(' ') else { continue };
        if h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        if let Some(x) = regla(e) {
            m.entry(h.to_ascii_lowercase()).or_default().push(x);
        }
    }
    m
}

fn sha256_hex(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(b))
}

/// La huella del token que trae la cabecera `Proxy-Authorization: Basic …` (la contraseña; el usuario no cuenta).
pub fn clave_de_cabecera(cabecera: &str) -> Option<String> {
    use base64::Engine;
    let l = cabecera.split("\r\n").find(|l| l.split(':').next().is_some_and(|n| n.trim().eq_ignore_ascii_case("proxy-authorization")))?;
    let v = l.split_once(':')?.1.trim();
    let (tipo, b64) = v.split_once(' ')?;
    if !tipo.eq_ignore_ascii_case("basic") {
        return None;
    }
    let d = base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()?;
    let t = String::from_utf8(d).ok()?;
    let (_, pass) = t.split_once(':')?;
    (!pass.is_empty()).then(|| sha256_hex(pass.as_bytes()))
}

/// ¿Se deja pasar? None: no. Some(true): por una entrada `host:puerto` (puede ser privada). Some(false): por nombre
/// (solo direcciones públicas).
pub fn decide(reglas: &[Regla], host: &str, puerto: u16) -> Option<bool> {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    let mut por_nombre = false;
    for r in reglas {
        match r {
            Regla::Exacto(x, p) if *x == h && *p == puerto => return Some(true),
            Regla::Nombre(x) if *x == h && puerto == 443 => por_nombre = true,
            Regla::Sufijo(x) if puerto == 443 && h.len() > x.len() + 1 && h.ends_with(x.as_str()) && h.as_bytes()[h.len() - x.len() - 1] == b'.' => por_nombre = true,
            _ => {}
        }
    }
    por_nombre.then_some(false)
}

/// Dirección pública de internet (no la red de casa, ni la del equipo, ni Tailscale, ni Docker).
pub fn publica(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_private() || v.is_loopback() || v.is_link_local() || v.is_unspecified() || v.is_broadcast() || v.is_multicast() || v.is_documentation()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xc0) == 64) // 100.64.0.0/10 (CGNAT, Tailscale)
                || (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0.0/24
                || (o[0] == 198 && (o[1] & 0xfe) == 18) // 198.18.0.0/15
                || o[0] >= 240)
        }
        IpAddr::V6(v) => {
            if let Some(m) = v.to_ipv4_mapped() {
                return publica(IpAddr::V4(m));
            }
            let s = v.segments();
            !(v.is_loopback() || v.is_unspecified() || v.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00 // fc00::/7
                || (s[0] & 0xffc0) == 0xfe80 // fe80::/10
                || (s[0] == 0x2001 && s[1] == 0x0db8) // documentación
                || (s[0] == 0x0064 && s[1] == 0xff9b)) // NAT64
        }
    }
}

// ---------- El proxy (`crewdeck salida <permitidos> <bloqueados>`) ----------

struct Lista {
    ruta: PathBuf,
    firma: Option<(SystemTime, u64)>,
    reglas: Vec<Regla>,
    por_agente: std::collections::HashMap<String, Vec<Regla>>,
}

static LISTA: Mutex<Option<Lista>> = Mutex::new(None);
static ANOTADOS: Mutex<Option<std::collections::HashMap<String, std::time::Instant>>> = Mutex::new(None);

/// Las reglas de todos y, con la huella de un token conocido, también las de ese agente. El segundo valor dice si
/// alguna regla de algún agente dejaría pasar ese destino (para pedir la contraseña con un 407 a quien no la mandó).
fn reglas_al_dia(clave: Option<&str>, host: &str, puerto: u16) -> (Vec<Regla>, bool) {
    let mut g = LISTA.lock().unwrap_or_else(|e| e.into_inner());
    let Some(l) = g.as_mut() else { return (vec![], false) };
    let firma = std::fs::metadata(&l.ruta).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
    if firma != l.firma {
        let t = std::fs::read_to_string(&l.ruta).unwrap_or_default();
        l.reglas = leer_reglas(&t);
        l.por_agente = leer_por_agente(&t);
        l.firma = firma;
    }
    let mut v = l.reglas.clone();
    if let Some(r) = clave.and_then(|c| l.por_agente.get(c)) {
        v.extend(r.iter().cloned());
    }
    let de_alguien = clave.is_none() && l.por_agente.values().any(|r| decide(r, host, puerto).is_some());
    (v, de_alguien)
}

fn anotar(registro: &Path, destino: &str) {
    {
        let mut g = ANOTADOS.lock().unwrap_or_else(|e| e.into_inner());
        let m = g.get_or_insert_with(Default::default);
        let ahora = std::time::Instant::now();
        if m.get(destino).is_some_and(|t| ahora.duration_since(*t) < Duration::from_secs(60)) {
            return;
        }
        if m.len() > 4096 {
            m.clear();
        }
        m.insert(destino.to_string(), ahora);
    }
    if std::fs::metadata(registro).is_ok_and(|m| m.len() > 256 * 1024) {
        let _ = std::fs::rename(registro, registro.with_extension("1"));
    }
    let seg = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(registro) {
        use std::io::Write;
        let _ = writeln!(f, "{seg} {destino}");
    }
}

pub fn main(args: &[String]) {
    let (Some(lista), Some(registro)) = (args.first(), args.get(1)) else {
        eprintln!("Uso: crewdeck salida <permitidos> <bloqueados>");
        std::process::exit(2);
    };
    *LISTA.lock().unwrap_or_else(|e| e.into_inner()) = Some(Lista { ruta: lista.into(), firma: None, reglas: vec![], por_agente: Default::default() });
    let registro = PathBuf::from(registro);
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("runtime");
    rt.block_on(async move {
        let oyente = match tokio::net::TcpListener::bind(("0.0.0.0", PUERTO)).await {
            Ok(o) => o,
            Err(e) => {
                eprintln!("No se pudo escuchar en el puerto {PUERTO}: {e}");
                std::process::exit(1);
            }
        };
        eprintln!("Salida de los agentes: escuchando en el puerto {PUERTO}");
        let cupo = std::sync::Arc::new(tokio::sync::Semaphore::new(256));
        loop {
            let Ok((s, _)) = oyente.accept().await else { continue };
            let Ok(permiso) = cupo.clone().try_acquire_owned() else { continue };
            let registro = registro.clone();
            tokio::spawn(async move {
                let _ = atender(s, &registro).await;
                drop(permiso);
            });
        }
    });
}

/// Lo que se entiende de la petición: destino y, si es HTTP sin túnel, la cabecera ya reescrita.
#[derive(Debug, PartialEq)]
pub struct Pedido {
    pub host: String,
    pub puerto: u16,
    /// None: CONNECT (túnel). Some: petición HTTP normal reescrita (forma de origen, `Connection: close`).
    pub cabecera: Option<Vec<u8>>,
}

/// Lee la cabecera de una petición al proxy (sin el cuerpo).
pub fn entender(cabecera: &str) -> Result<Pedido, &'static str> {
    let mut lineas = cabecera.split("\r\n");
    let primera = lineas.next().unwrap_or("");
    let mut partes = primera.split(' ');
    let (metodo, destino, version) = (partes.next().unwrap_or(""), partes.next().unwrap_or(""), partes.next().unwrap_or(""));
    if partes.next().is_some() || !version.starts_with("HTTP/1.") || metodo.is_empty() || !metodo.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err("petición no válida");
    }
    if metodo == "CONNECT" {
        let (host, puerto) = separar_host_puerto(destino).ok_or("destino no válido")?;
        return Ok(Pedido { host, puerto: puerto.ok_or("falta el puerto")?, cabecera: None });
    }
    let resto = destino.strip_prefix("http://").ok_or("solo se aceptan CONNECT o http://")?;
    let (autoridad, ruta) = match resto.find('/') {
        Some(i) => (&resto[..i], &resto[i..]),
        None => (resto, "/"),
    };
    if autoridad.contains('@') {
        return Err("destino no válido");
    }
    let (host, puerto) = separar_host_puerto(autoridad).ok_or("destino no válido")?;
    let mut nueva = format!("{metodo} {ruta} {version}\r\n");
    for l in lineas {
        if l.is_empty() {
            continue;
        }
        let nombre = l.split(':').next().unwrap_or("").trim().to_ascii_lowercase();
        if nombre.starts_with("proxy-") || nombre == "connection" || nombre == "keep-alive" {
            continue;
        }
        nueva.push_str(l);
        nueva.push_str("\r\n");
    }
    nueva.push_str("Connection: close\r\n\r\n");
    Ok(Pedido { host, puerto: puerto.unwrap_or(80), cabecera: Some(nueva.into_bytes()) })
}

async fn atender(mut c: tokio::net::TcpStream, registro: &Path) -> std::io::Result<()> {
    // La cabecera, como mucho 16 KiB y 30 s.
    let mut buf = Vec::with_capacity(2048);
    let fin = tokio::time::timeout(Duration::from_secs(30), async {
        let mut t = [0u8; 2048];
        loop {
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                return Ok::<usize, std::io::Error>(i + 4);
            }
            if buf.len() > 16 * 1024 {
                return Err(std::io::Error::other("cabecera demasiado larga"));
            }
            let n = c.read(&mut t).await?;
            if n == 0 {
                return Err(std::io::Error::other("cerrada"));
            }
            buf.extend_from_slice(&t[..n]);
        }
    })
    .await
    .map_err(|_| std::io::Error::other("tiempo"))??;
    let cabecera = String::from_utf8_lossy(&buf[..fin]).to_string();
    let pedido = match entender(&cabecera) {
        Ok(p) => p,
        Err(m) => return responder(&mut c, 400, m).await,
    };
    let destino = if pedido.host.contains(':') { format!("[{}]:{}", pedido.host, pedido.puerto) } else { format!("{}:{}", pedido.host, pedido.puerto) };
    let clave = clave_de_cabecera(&cabecera);
    let (reglas, de_alguien) = reglas_al_dia(clave.as_deref(), &pedido.host, pedido.puerto);
    let Some(exacto) = decide(&reglas, &pedido.host, pedido.puerto) else {
        // Es de un agente con acceso y el cliente no mandó su contraseña: se la pide (algunos solo la mandan así).
        if de_alguien {
            return responder(&mut c, 407, "Crewdeck: este destino necesita la contraseña del agente (va en HTTPS_PROXY).").await;
        }
        anotar(registro, &destino);
        let m = format!("Crewdeck no deja salir a {destino}: no está en la lista de sitios de los agentes. El usuario puede permitirlo en Agentes → Salida a internet.");
        return responder(&mut c, 403, &m).await;
    };
    let dirs: Vec<std::net::SocketAddr> = match tokio::time::timeout(Duration::from_secs(10), tokio::net::lookup_host((pedido.host.as_str(), pedido.puerto))).await {
        Ok(Ok(d)) => d.filter(|a| exacto || publica(a.ip())).collect(),
        _ => vec![],
    };
    if dirs.is_empty() {
        anotar(registro, &destino);
        return responder(&mut c, 502, &format!("Crewdeck no pudo llegar a {destino} (no se resuelve o apunta a una dirección privada).")).await;
    }
    let mut remoto = None;
    for a in dirs.iter().take(4) {
        if let Ok(Ok(s)) = tokio::time::timeout(Duration::from_secs(10), tokio::net::TcpStream::connect(a)).await {
            remoto = Some(s);
            break;
        }
    }
    let Some(mut r) = remoto else {
        return responder(&mut c, 502, &format!("Crewdeck no pudo conectar con {destino}.")).await;
    };
    match &pedido.cabecera {
        None => c.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await?,
        Some(h) => r.write_all(h).await?,
    }
    // Lo que el cliente ya mandó detrás de la cabecera (cuerpo o el inicio del TLS).
    if buf.len() > fin {
        r.write_all(&buf[fin..]).await?;
    }
    let _ = tokio::io::copy_bidirectional(&mut c, &mut r).await;
    Ok(())
}

async fn responder(c: &mut tokio::net::TcpStream, codigo: u16, m: &str) -> std::io::Result<()> {
    let texto = match codigo {
        400 => "Bad Request",
        403 => "Forbidden",
        407 => "Proxy Authentication Required",
        _ => "Bad Gateway",
    };
    let pedir = if codigo == 407 { "Proxy-Authenticate: Basic realm=\"crewdeck\"\r\n" } else { "" };
    let r = format!("HTTP/1.1 {codigo} {texto}\r\n{pedir}Content-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{m}", m.len());
    c.write_all(r.as_bytes()).await?;
    c.shutdown().await
}

// ---------- En el núcleo ----------

static LIBRES: Mutex<BTreeSet<i64>> = Mutex::new(BTreeSet::new());
static SECRETO: Mutex<String> = Mutex::new(String::new());

/// El token del proxy de un agente (sale del secreto del núcleo: no hace falta guardarlo).
pub fn token(id: i64) -> String {
    let s = SECRETO.lock().unwrap_or_else(|e| e.into_inner()).clone();
    sha256_hex(format!("{s}:agente:{id}").as_bytes())[..40].to_string()
}

/// Lo que ve el proxy de ese token (va en las líneas `@…` de la lista).
pub fn huella(id: i64) -> String {
    sha256_hex(token(id).as_bytes())
}

/// La dirección del proxy con el usuario y el token del agente.
pub fn proxy_de(id: i64) -> String {
    format!("http://a{id}:{}@{HOST_PROXY}", token(id))
}

/// ¿Este agente va con internet libre (red normal de Docker, sin proxy)?
pub fn libre(id: i64) -> bool {
    LIBRES.lock().unwrap_or_else(|e| e.into_inner()).contains(&id)
}

pub fn cargar_libres(datos: &crate::datos::Datos) {
    let v: BTreeSet<i64> = datos.ajuste(AJUSTE_LIBRES).unwrap_or_default().split(',').filter_map(|x| x.trim().parse().ok()).collect();
    *LIBRES.lock().unwrap_or_else(|e| e.into_inner()) = v;
    // El secreto de los tokens del proxy: se crea una vez y se queda en la base de datos.
    let s = datos.ajuste(AJUSTE_SECRETO).filter(|s| s.len() == 64).unwrap_or_else(|| {
        let s = hex::encode(rand::random::<[u8; 32]>());
        let _ = datos.poner_ajuste(AJUSTE_SECRETO, &s);
        s
    });
    *SECRETO.lock().unwrap_or_else(|e| e.into_inner()) = s;
}

pub fn poner_libre(datos: &crate::datos::Datos, id: i64, si: bool) -> Result<(), String> {
    let mut v = LIBRES.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if si {
        v.insert(id);
    } else {
        v.remove(&id);
    }
    let t: Vec<String> = v.iter().map(|x| x.to_string()).collect();
    datos.poner_ajuste(AJUSTE_LIBRES, &t.join(",")).map_err(|_| "No se pudo guardar".to_string())?;
    *LIBRES.lock().unwrap_or_else(|e| e.into_inner()) = v;
    Ok(())
}

/// Los argumentos de `docker run` del agente para su red.
pub fn args_red(id: i64) -> Vec<String> {
    if libre(id) {
        return vec![];
    }
    let mut v = vec!["--network".to_string(), RED.to_string()];
    let proxy = proxy_de(id);
    for k in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"] {
        v.push("-e".into());
        v.push(format!("{k}={proxy}"));
    }
    for k in ["NO_PROXY", "no_proxy"] {
        v.push("-e".into());
        v.push(format!("{k}={SIN_PROXY}"));
    }
    // Node 22+ solo usa el proxy en fetch() con esto.
    v.push("-e".into());
    v.push("NODE_USE_ENV_PROXY=1".into());
    v
}

/// Redes en las que está ahora el contenedor.
pub async fn redes_del_contenedor(nombre: &str) -> Option<BTreeSet<String>> {
    let s = docker(&["inspect", "-f", "{{range $k, $v := .NetworkSettings.Networks}}{{$k}}\n{{end}}", nombre]).await.ok()?;
    Some(s.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
}

/// El `HTTPS_PROXY` con el que se creó el contenedor (para rehacer los de antes, sin token propio).
pub async fn proxy_del_contenedor(nombre: &str) -> Option<String> {
    let s = docker(&["inspect", "-f", "{{range .Config.Env}}{{println .}}{{end}}", nombre]).await.ok()?;
    Some(s.lines().find_map(|l| l.strip_prefix("HTTPS_PROXY=")).unwrap_or("").to_string())
}

/// ¿Lleva el proxy que le toca? (Con internet libre no lleva ninguno.)
pub fn proxy_correcto(id: i64, actual: &str) -> bool {
    if libre(id) { actual.is_empty() } else { actual == proxy_de(id) }
}

/// ¿El contenedor del agente está en la red que le toca? (Si no, hay que volver a crearlo.)
pub fn red_correcta(id: i64, redes: &BTreeSet<String>) -> bool {
    if libre(id) {
        !redes.contains(RED)
    } else {
        redes.len() == 1 && redes.contains(RED)
    }
}

pub fn extras(datos: &crate::datos::Datos) -> Vec<String> {
    datos.ajuste(AJUSTE_EXTRAS).unwrap_or_default().lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()
}

/// Guarda la lista del usuario (normalizada). Error con la primera entrada que no vale.
pub fn poner_extras(datos: &crate::datos::Datos, lineas: &[String]) -> Result<Vec<String>, String> {
    let mut v = vec![];
    for l in lineas.iter().map(|l| l.trim()).filter(|l| !l.is_empty()) {
        let r = regla(l).ok_or_else(|| format!("«{}» no es un sitio válido (usa ejemplo.com, *.ejemplo.com o host:puerto)", l.chars().take(80).collect::<String>()))?;
        let t = match r {
            Regla::Nombre(h) => h,
            Regla::Sufijo(s) => format!("*.{s}"),
            Regla::Exacto(h, p) if h.contains(':') => format!("[{h}]:{p}"),
            Regla::Exacto(h, p) => format!("{h}:{p}"),
        };
        if !v.contains(&t) {
            v.push(t);
        }
    }
    if v.len() > 200 {
        return Err("Como mucho 200 sitios".into());
    }
    datos.poner_ajuste(AJUSTE_EXTRAS, &v.join("\n")).map_err(|_| "No se pudo guardar".to_string())?;
    Ok(v)
}

/// Todos los sitios de los motores, sin repetir.
pub fn de_motores() -> Vec<String> {
    let mut v: Vec<String> = vec![];
    for (_, l) in MOTORES {
        for s in l.iter() {
            if !v.iter().any(|x| x == s) {
                v.push(s.to_string());
            }
        }
    }
    v
}

fn dir(datos: &Path) -> PathBuf {
    datos.join("salida")
}

/// Escribe la lista que lee el proxy (los motores, lo del usuario y los Ollama de casa que use OpenCode) y lo de cada
/// agente (`por_agente`: agente → `host:puerto`, las apps de la casa a las que tiene acceso).
pub fn escribir_lista(datos_dir: &Path, datos: &crate::datos::Datos, ollamas: &[String], por_agente: &[(i64, String)]) -> Result<(), String> {
    let d = dir(datos_dir);
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let mut t = String::from("# La escribe Crewdeck: se cambia en Agentes → Salida a internet.\n");
    for s in extras(datos).into_iter().chain(ollamas.iter().cloned()) {
        t.push_str(&s);
        t.push('\n');
    }
    // Revisión externa, punto 8: los sitios de cada motor, solo para los agentes de ese motor (con el token de cada uno).
    t.push_str("# Sitios del motor de cada agente.\n");
    for (id, tipo) in agentes_y_motor(datos) {
        for s in sitios_de_motor(&tipo) {
            t.push_str(&format!("@{} {s}\n", huella(id)));
        }
    }
    if !por_agente.is_empty() {
        t.push_str("# Apps de la casa, solo para el agente con ese token (Docker → el contenedor → Agentes).\n");
    }
    for (id, s) in por_agente {
        if regla(s).is_some() {
            t.push_str(&format!("@{} {s}\n", huella(*id)));
        }
    }
    let tmp = d.join("permitidos.tmp");
    std::fs::write(&tmp, t).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, d.join("permitidos")).map_err(|e| e.to_string())
}

/// Los sitios del motor de un tipo de agente (los de IA local usan OpenCode).
pub fn sitios_de_motor(tipo: &str) -> &'static [&'static str] {
    let motor = if tipo == crate::ia_local::TIPO { "opencode" } else { tipo };
    MOTORES.iter().find(|(m, _)| *m == motor).map(|(_, l)| *l).unwrap_or(&[])
}

fn agentes_y_motor(datos: &crate::datos::Datos) -> Vec<(i64, String)> {
    let c = datos.c();
    let Ok(mut q) = c.prepare("SELECT id, tipo FROM agentes") else { return vec![] };
    q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default()
}

/// `host:puerto` de una dirección de Ollama (`http://192.168.0.50:11434`), para la lista.
pub fn entrada_de_url(url: &str) -> Option<String> {
    let resto = url.split("://").nth(1).unwrap_or(url);
    let autoridad = resto.split('/').next().unwrap_or("");
    let (h, p) = separar_host_puerto(&autoridad.to_ascii_lowercase())?;
    let p = p.unwrap_or(if url.starts_with("https://") { 443 } else { 80 });
    Some(if h.contains(':') { format!("[{h}]:{p}") } else { format!("{h}:{p}") })
}

/// Los últimos sitios rechazados: (destino, veces, último momento), del más reciente al más antiguo.
pub fn bloqueados(datos_dir: &Path) -> Vec<(String, u64, i64)> {
    let d = dir(datos_dir);
    let mut texto = std::fs::read_to_string(d.join("bloqueados.1")).unwrap_or_default();
    texto.push_str(&std::fs::read_to_string(d.join("bloqueados")).unwrap_or_default());
    let mut m: std::collections::HashMap<String, (u64, i64)> = Default::default();
    for l in texto.lines() {
        let Some((t, dest)) = l.split_once(' ') else { continue };
        let Ok(t) = t.parse::<i64>() else { continue };
        let e = m.entry(dest.chars().take(270).collect()).or_insert((0, 0));
        e.0 += 1;
        e.1 = e.1.max(t);
    }
    let mut v: Vec<(String, u64, i64)> = m.into_iter().map(|(k, (n, t))| (k, n, t)).collect();
    v.sort_by(|a, b| b.2.cmp(&a.2));
    v.truncate(30);
    v
}

async fn docker(args: &[&str]) -> Result<String, String> {
    let s = Command::new("docker").args(args).stdin(std::process::Stdio::null()).output().await.map_err(|e| format!("No se pudo ejecutar docker: {e}"))?;
    if s.status.success() {
        Ok(String::from_utf8_lossy(&s.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&s.stderr).trim().chars().take(300).collect())
    }
}

/// La imagen del proxy: versión y huella de este binario (con la misma versión y otro binario, p. ej. un arreglo, el
/// proxy viejo no entendería la lista nueva).
fn imagen() -> String {
    static HUELLA: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let h = HUELLA.get_or_init(|| std::env::current_exe().and_then(std::fs::read).map(|b| sha256_hex(&b)[..12].to_string()).unwrap_or_default());
    if h.is_empty() { format!("crewdeck-salida:{}", crate::VERSION) } else { format!("crewdeck-salida:{}-{h}", crate::VERSION) }
}

/// Deja lista la red sin salida y el proxy (imagen con este mismo binario). Se llama al arrancar, antes de poner al
/// día los contenedores de los agentes.
pub async fn asegurar(datos_dir: &Path) -> Result<(), String> {
    // La red: interna (sin salida). Si alguien la creó con salida, se rehace (solo si no hay nadie dentro).
    match docker(&["network", "inspect", "-f", "{{.Internal}}", RED]).await {
        Ok(s) if s == "true" => {}
        Ok(_) => {
            docker(&["network", "rm", RED]).await.map_err(|m| format!("la red {RED} tiene salida a internet y no se pudo rehacer: {m}"))?;
            docker(&["network", "create", "--internal", "--label", "crewdeck=1", RED]).await?;
        }
        Err(_) => {
            docker(&["network", "create", "--internal", "--label", "crewdeck=1", RED]).await?;
        }
    }
    // La imagen del proxy: una por versión de Crewdeck.
    let img = imagen();
    if docker(&["image", "inspect", "-f", "{{.Id}}", &img]).await.is_err() {
        let d = datos_dir.join("imagenes").join("salida");
        tokio::fs::create_dir_all(&d).await.map_err(|e| e.to_string())?;
        let yo = crate::ejecutable().map_err(|e| e.to_string())?;
        tokio::fs::copy(&yo, d.join("crewdeck")).await.map_err(|e| format!("No se pudo copiar el binario: {e}"))?;
        // bookworm: la misma glibc que el compilador (y comparte capas con las imágenes de los agentes).
        tokio::fs::write(d.join("Dockerfile"), "FROM debian:bookworm-slim\nCOPY crewdeck /usr/local/bin/crewdeck\nENTRYPOINT [\"/usr/local/bin/crewdeck\", \"salida\"]\n").await.map_err(|e| e.to_string())?;
        let r = docker(&["build", "-q", "-t", &img, &d.to_string_lossy()]).await;
        let _ = tokio::fs::remove_file(d.join("crewdeck")).await;
        r.map_err(|m| format!("No se pudo preparar la imagen del proxy de salida: {m}"))?;
    }
    // El contenedor: con esta imagen, encendido, en la red normal y en la de los agentes.
    let actual = docker(&["inspect", "-f", "{{.Config.Image}} {{.State.Running}}", CONTENEDOR]).await.ok();
    if actual.as_deref() != Some(&format!("{img} true")) {
        let _ = docker(&["rm", "-f", CONTENEDOR]).await;
        use std::os::unix::fs::MetadataExt;
        let d = dir(datos_dir);
        std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
        let m = std::fs::metadata(&d).map_err(|e| e.to_string())?;
        let usuario = format!("{}:{}", m.uid(), m.gid());
        let vol = format!("{}:/salida", d.to_string_lossy());
        docker(&[
            "run", "-d", "--name", CONTENEDOR, "--restart", "unless-stopped", "--label", "crewdeck.salida=1", "--user", &usuario, "--read-only", "--cap-drop", "ALL", "--security-opt", "no-new-privileges", "--memory", "128m",
            "--pids-limit", "256", "-v", &vol, "--network", "bridge", &img, "/salida/permitidos", "/salida/bloqueados",
        ])
        .await
        .map_err(|m| format!("No se pudo arrancar el proxy de salida: {m}"))?;
        // Las imágenes de proxies anteriores ya no las usa nadie.
        if let Ok(l) = docker(&["image", "ls", "--format", "{{.Repository}}:{{.Tag}}", "crewdeck-salida"]).await {
            for vieja in l.lines().map(str::trim).filter(|x| x.starts_with("crewdeck-salida:") && *x != img) {
                let _ = docker(&["image", "rm", vieja]).await;
            }
        }
    }
    if !redes_del_contenedor(CONTENEDOR).await.is_some_and(|r| r.contains(RED)) {
        docker(&["network", "connect", RED, CONTENEDOR]).await.map_err(|m| format!("No se pudo unir el proxy a la red de los agentes: {m}"))?;
    }
    Ok(())
}

/// Ollama de este servidor, también en la red de los agentes (así lo alcanzan sin salir a internet).
pub async fn acercar_ollama(agente: i64, contenedor_ollama: &str, red_ollama: &str) -> Result<(), String> {
    if libre(agente) {
        return crate::agentes::unir_a_red(agente, red_ollama).await;
    }
    match docker(&["network", "connect", RED, contenedor_ollama]).await {
        Ok(_) => Ok(()),
        Err(m) if m.contains("already exists") || m.contains("already attached") || m.contains("is already connected") => Ok(()),
        Err(m) => Err(m),
    }
}

#[cfg(test)]
mod pruebas {
    /// Revisión externa, punto 8: cada motor solo con sus sitios.
    #[test]
    fn sitios_por_motor() {
        assert!(super::sitios_de_motor("claude").contains(&"api.anthropic.com"));
        assert!(!super::sitios_de_motor("claude").iter().any(|s| s.contains("googleapis")));
        assert!(super::sitios_de_motor("codex").iter().all(|s| s.contains("openai") || s.contains("chatgpt")));
        assert_eq!(super::sitios_de_motor(crate::ia_local::TIPO), super::sitios_de_motor("opencode"));
        assert!(super::sitios_de_motor("eco").is_empty());
    }

    use super::*;

    #[test]
    fn reglas_y_decision() {
        let r = leer_reglas("# comentario\napi.anthropic.com\n*.googleapis.com\n192.168.0.50:11434\nrouter\nhttps://Ejemplo.COM/\n[fd00::1]:11434\n");
        assert_eq!(r.len(), 5, "«router» (sin punto) no vale: {r:?}");
        assert_eq!(decide(&r, "api.anthropic.com", 443), Some(false));
        assert_eq!(decide(&r, "API.anthropic.com.", 443), Some(false));
        assert_eq!(decide(&r, "api.anthropic.com", 80), None, "por nombre solo el 443");
        assert_eq!(decide(&r, "evil-api.anthropic.com", 443), None);
        assert_eq!(decide(&r, "x.googleapis.com", 443), Some(false));
        assert_eq!(decide(&r, "googleapis.com", 443), None, "*.x no incluye x");
        assert_eq!(decide(&r, "x.googleapis.com.malo.com", 443), None);
        assert_eq!(decide(&r, "xgoogleapis.com", 443), None);
        assert_eq!(decide(&r, "192.168.0.50", 11434), Some(true));
        assert_eq!(decide(&r, "192.168.0.50", 22), None);
        assert_eq!(decide(&r, "ejemplo.com", 443), Some(false));
        assert_eq!(decide(&r, "fd00::1", 11434), Some(true));
        assert_eq!(decide(&r, "pastebin.com", 443), None);
    }

    #[test]
    fn direcciones_publicas() {
        for p in ["8.8.8.8", "1.1.1.1", "2606:4700::1111"] {
            assert!(publica(p.parse().unwrap()), "{p}");
        }
        for p in ["127.0.0.1", "10.0.0.1", "192.168.0.33", "172.17.0.1", "169.254.169.254", "100.100.1.1", "0.0.0.0", "::1", "fd12::1", "fe80::1", "::ffff:192.168.0.1", "224.0.0.1", "255.255.255.255"] {
            assert!(!publica(p.parse().unwrap()), "{p}");
        }
    }

    #[test]
    fn entender_peticiones() {
        let p = entender("CONNECT api.anthropic.com:443 HTTP/1.1\r\nHost: api.anthropic.com:443\r\n\r\n").unwrap();
        assert_eq!((p.host.as_str(), p.puerto, p.cabecera.is_none()), ("api.anthropic.com", 443, true));
        let p = entender("CONNECT [2606:4700::1111]:443 HTTP/1.1\r\n\r\n").unwrap();
        assert_eq!((p.host.as_str(), p.puerto), ("2606:4700::1111", 443));
        let p = entender("POST http://192.168.0.50:11434/api/chat HTTP/1.1\r\nHost: 192.168.0.50:11434\r\nProxy-Authorization: x\r\nConnection: keep-alive\r\nContent-Length: 2\r\n\r\n").unwrap();
        assert_eq!((p.host.as_str(), p.puerto), ("192.168.0.50", 11434));
        let h = String::from_utf8(p.cabecera.unwrap()).unwrap();
        assert!(h.starts_with("POST /api/chat HTTP/1.1\r\n") && h.contains("Content-Length: 2\r\n") && h.ends_with("Connection: close\r\n\r\n"), "{h}");
        assert!(!h.to_lowercase().contains("proxy-authorization") && !h.contains("keep-alive"));
        assert_eq!(entender("GET http://ejemplo.com HTTP/1.1\r\n\r\n").unwrap().puerto, 80);
        for malo in ["GET / HTTP/1.1\r\n\r\n", "GET https://x.com/ HTTP/1.1\r\n\r\n", "CONNECT x.com HTTP/1.1\r\n\r\n", "GET http://a@b.com/ HTTP/1.1\r\n\r\n", "get http://x.com/ HTTP/1.1\r\n\r\n", "GET http://x.com/ HTTP/2\r\n\r\n"] {
            assert!(entender(malo).is_err(), "{malo}");
        }
    }

    #[test]
    fn reglas_por_agente() {
        use base64::Engine;
        let h = sha256_hex(b"secreto1");
        let t = format!("api.anthropic.com\n@{h} 192.168.0.10:8096\n@corta 192.168.0.10:22\n@{h} no vale\n");
        assert_eq!(leer_reglas(&t).len(), 1, "las líneas @ no son de todos");
        let m = leer_por_agente(&t);
        assert_eq!(m.len(), 1);
        assert_eq!(m[&h], vec![Regla::Exacto("192.168.0.10".into(), 8096)]);
        let b = base64::engine::general_purpose::STANDARD.encode("a5:secreto1");
        let cab = format!("CONNECT 192.168.0.10:8096 HTTP/1.1\r\nHost: x\r\nProxy-Authorization: Basic {b}\r\n\r\n");
        assert_eq!(clave_de_cabecera(&cab).as_deref(), Some(h.as_str()));
        assert_eq!(clave_de_cabecera(&cab.replace("Proxy-Authorization", "proxy-authorization")).as_deref(), Some(h.as_str()));
        assert!(clave_de_cabecera("CONNECT x:1 HTTP/1.1\r\nProxy-Authorization: Bearer abc\r\n\r\n").is_none());
        assert!(clave_de_cabecera("CONNECT x:1 HTTP/1.1\r\n\r\n").is_none());
        let vacia = base64::engine::general_purpose::STANDARD.encode("a5:");
        assert!(clave_de_cabecera(&format!("CONNECT x:1 HTTP/1.1\r\nProxy-Authorization: Basic {vacia}\r\n\r\n")).is_none());
    }

    #[test]
    fn tokens_distintos_por_agente() {
        *SECRETO.lock().unwrap() = "s".repeat(64);
        assert_ne!(token(1), token(2));
        assert_eq!(token(1), token(1));
        assert_eq!(huella(1), sha256_hex(token(1).as_bytes()));
        assert!(proxy_de(3).starts_with("http://a3:") && proxy_de(3).ends_with("@crewdeck-salida:3128"));
    }

    #[test]
    fn entradas() {
        assert_eq!(entrada_de_url("http://192.168.0.50:11434").as_deref(), Some("192.168.0.50:11434"));
        assert_eq!(entrada_de_url("http://ollama.casa.lan/").as_deref(), Some("ollama.casa.lan:80"));
        assert_eq!(entrada_de_url("http://[fd00::1]:11434/v1").as_deref(), Some("[fd00::1]:11434"));
        assert_eq!(regla("[fd00::1]:11434"), Some(Regla::Exacto("fd00::1".into(), 11434)));
        assert_eq!(regla("x.com:0"), None);
        assert_eq!(regla("*.com"), None);
    }
}
