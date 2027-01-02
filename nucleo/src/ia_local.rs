//! IA local (encargo 64, DISENO §5.2 y §5.9): Ollama (y Open WebUI) instalados con un botón, con detección de GPU,
//! y agentes de tipo `ollama` que conversan en las salas con un modelo de ese Ollama.
//! Las órdenes de Docker son fijas (lista cerrada, como la caja de pruebas): nada de lo que escribe la persona entra
//! en ellas. Con Ollama se habla por HTTP (curl), solo con direcciones de casa. Estos agentes no tienen contenedor.

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Tipo de agente de la IA local (sin contenedor).
pub const TIPO: &str = "ollama";
pub const NOMBRE_TIPO: &str = "IA local (Ollama)";
/// 2027-01-02: de 0.12.6 a 0.40.26 por la API de Anthropic (`/v1/messages`, para «IA local Claude Code»; probado en Nexus:
/// la 0.12.6 da 404 y la 0.40.26 responde).
const VERSION_OLLAMA: &str = "0.40.26";
/// La primera versión de Ollama con la API de Anthropic.
const OLLAMA_ANTHROPIC: (u32, u32) = (0, 14);
const IMAGEN_WEBUI: &str = "ghcr.io/open-webui/open-webui:v0.14.3";
const CONT_OLLAMA: &str = "crewdeck-ollama";
/// Contexto de Ollama: con el de fábrica (4096) OpenCode no cabe y Ollama recorta el principio del mensaje.
const CONTEXTO_OLLAMA: &str = "OLLAMA_CONTEXT_LENGTH=8192";
const CONT_WEBUI: &str = "crewdeck-open-webui";
const RED: &str = "crewdeck-ia";
pub(crate) const PUERTO_OLLAMA: u16 = 11434;
pub(crate) const PUERTO_WEBUI: u16 = 3080;
const ESPERA_TURNO: u64 = 15 * 60;
const MAX_URL: usize = 200;

/// Modelos sugeridos: (modelo, tamaño aproximado, para qué).
pub(crate) const SUGERIDOS: &[(&str, &str, &str)] = &[
    ("llama3.2:1b", "1,3 GB", "El más ligero: para equipos modestos y sin GPU."),
    ("llama3.2:3b", "2 GB", "Rápido y suficiente para tareas sencillas; va bien sin GPU."),
    ("gemma3:4b", "3,3 GB", "Equilibrado, de Google; mejor con GPU."),
    ("qwen2.5:7b", "4,7 GB", "Buen español y razonamiento; pide GPU o paciencia."),
    ("qwen2.5-coder:7b", "4,7 GB", "Para programar."),
];

/// Guion fijo de detección de GPU (aquí con `sh -c`, en otro equipo por SSH). Una línea por cosa encontrada.
pub(crate) const GUION_GPU: &str = "for d in /dev/nvidia0 /dev/kfd /dev/dri; do [ -e \"$d\" ] && echo \"dev=$d\"; done; \
command -v nvidia-smi >/dev/null 2>&1 && nvidia-smi --query-gpu=name,memory.total --format=csv,noheader 2>/dev/null | head -n 1 | sed 's/^/nvidia=/'; \
docker info --format '{{json .Runtimes}}' 2>/dev/null | grep -q nvidia && echo runtime=nvidia; true";

pub fn es_local(tipo: &str) -> bool {
    tipo == TIPO
}

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS ia_servidores (
           id INTEGER PRIMARY KEY, nombre TEXT NOT NULL, url TEXT NOT NULL UNIQUE, equipo INTEGER,
           instalado INTEGER NOT NULL DEFAULT 0, gpu TEXT, webui INTEGER NOT NULL DEFAULT 0,
           estado TEXT NOT NULL DEFAULT 'lista', fase TEXT, error TEXT, creado INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS agentes_ia (
           agente INTEGER PRIMARY KEY REFERENCES agentes(id) ON DELETE CASCADE,
           servidor INTEGER NOT NULL REFERENCES ia_servidores(id), modelo TEXT NOT NULL);",
    )?;
    // Respuestas del proyecto (2026-12-21): cómo se llega al Ollama de otro equipo y el apagado automático.
    let _ = c.execute("ALTER TABLE ia_servidores ADD COLUMN exposicion TEXT", []);
    let _ = c.execute("ALTER TABLE ia_servidores ADD COLUMN apagar_min INTEGER", []);
    // El acceso de «Mis apps» con el que se abre Open WebUI de este servidor (por el intermediario, con la sesión).
    let _ = c.execute("ALTER TABLE ia_servidores ADD COLUMN webui_acceso INTEGER", []);
    // Lo que quedó a medias al apagarse Crewdeck no sigue solo.
    c.execute("UPDATE ia_servidores SET estado='error', fase=NULL, error='La instalación se interrumpió al reiniciar Crewdeck. Vuelve a intentarlo.' WHERE estado='preparando'", [])?;
    Ok(())
}

// ---------- Validaciones ----------

fn de_casa(host: &str) -> bool {
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        return ip.is_private() || ip.is_loopback() || ip.is_link_local();
    }
    if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
        return ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00 || (ip.segments()[0] & 0xffc0) == 0xfe80;
    }
    !host.contains('.') || [".local", ".lan", ".home", ".internal", ".home.arpa"].iter().any(|s| host.ends_with(s))
}

/// Dirección de un Ollama: `http(s)://equipo[:puerto]`, sin ruta, y solo de casa. Devuelve la forma limpia.
pub(crate) fn url_valida(u: &str) -> Result<String, &'static str> {
    let u = u.trim().trim_end_matches('/').to_ascii_lowercase();
    if u.is_empty() || u.len() > MAX_URL {
        return Err("La dirección está vacía o es demasiado larga");
    }
    let (esquema, resto) = if let Some(r) = u.strip_prefix("http://") {
        ("http", r)
    } else if let Some(r) = u.strip_prefix("https://") {
        ("https", r)
    } else {
        return Err("La dirección debe empezar por http:// o https://");
    };
    if resto.is_empty() || resto.chars().any(|c| c.is_whitespace() || c.is_control() || "/?#@\\\"'`<>".contains(c)) {
        return Err("Escribe solo el equipo y el puerto, por ejemplo http://192.168.0.20:11434");
    }
    let (host, puerto) = if let Some(r) = resto.strip_prefix('[') {
        let (h, p) = r.split_once(']').ok_or("La dirección no es válida")?;
        if !h.chars().all(|c| c.is_ascii_hexdigit() || c == ':') {
            return Err("La dirección no es válida");
        }
        (h, if p.is_empty() { None } else { Some(p.strip_prefix(':').ok_or("La dirección no es válida")?) })
    } else {
        match resto.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (resto, None),
        }
    };
    if host.is_empty() || (!resto.starts_with('[') && !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')) || host.starts_with('-') || host.starts_with('.') {
        return Err("La dirección no es válida");
    }
    if let Some(p) = puerto {
        if !p.parse::<u16>().is_ok_and(|n| n > 0) {
            return Err("El puerto no es válido");
        }
    }
    if !de_casa(host) {
        return Err("Solo direcciones de tu casa: una IP privada, localhost o un nombre .local o .lan");
    }
    Ok(format!("{esquema}://{resto}"))
}

/// Nombre de modelo de Ollama: letras, números y `._:/-`, sin `..` ni nada raro al principio.
pub(crate) fn modelo_valido(m: &str) -> bool {
    !m.is_empty() && m.len() <= 150 && !m.starts_with(['/', '.', '-', ':']) && !m.contains("..") && m.chars().all(|c| c.is_ascii_alphanumeric() || "._:/-".contains(c))
}

fn nombre_agente_valido(n: &str) -> bool {
    (1..=32).contains(&n.chars().count()) && n.chars().all(|c| c.is_alphanumeric() || " ._-".contains(c))
}

/// La dirección del Ollama de este servidor (se puede cambiar en el entorno, para las pruebas).
fn url_local() -> String {
    std::env::var("CREWDECK_OLLAMA_URL").ok().and_then(|u| url_valida(&u).ok()).unwrap_or_else(|| format!("http://127.0.0.1:{PUERTO_OLLAMA}"))
}

// ---------- GPU ----------

#[derive(Debug, PartialEq, Clone)]
pub(crate) struct Gpu {
    /// "nvidia", "amd" o "cpu": lo que hay en el equipo.
    pub clase: &'static str,
    pub nombre: Option<String>,
    /// Docker puede usarla (runtime de NVIDIA, o /dev/dri para AMD).
    pub lista: bool,
}

impl Gpu {
    /// Con qué se instala de verdad: "nvidia", "amd" o "cpu".
    pub fn uso(&self) -> &'static str {
        if self.lista { self.clase } else { "cpu" }
    }
    pub fn aviso(&self) -> Option<&'static str> {
        match (self.clase, self.lista) {
            ("nvidia", false) => Some("Hay una GPU NVIDIA, pero Docker no la puede usar: falta NVIDIA Container Toolkit. Se instala sin GPU (más lento)."),
            ("amd", false) => Some("Hay una GPU AMD, pero falta /dev/dri: se instala sin GPU (más lento)."),
            ("cpu", _) => Some("No se encontró una GPU compatible (NVIDIA o AMD): irá con el procesador. Usa modelos pequeños."),
            _ => None,
        }
    }
}

pub(crate) fn leer_gpu(s: &str) -> Gpu {
    let l: Vec<&str> = s.lines().map(str::trim).collect();
    let nombre = l.iter().find_map(|x| x.strip_prefix("nvidia=")).map(|x| x.trim().chars().take(120).collect::<String>()).filter(|x| !x.is_empty());
    if nombre.is_some() || l.contains(&"dev=/dev/nvidia0") {
        return Gpu { clase: "nvidia", nombre, lista: l.contains(&"runtime=nvidia") };
    }
    if l.contains(&"dev=/dev/kfd") {
        return Gpu { clase: "amd", nombre: None, lista: l.contains(&"dev=/dev/dri") };
    }
    Gpu { clase: "cpu", nombre: None, lista: true }
}

pub(crate) fn imagen_ollama(g: &Gpu) -> String {
    if g.uso() == "amd" { format!("ollama/ollama:{VERSION_OLLAMA}-rocm") } else { format!("ollama/ollama:{VERSION_OLLAMA}") }
}

async fn detectar_gpu(e: &Estado, equipo: i64) -> Result<Gpu, String> {
    let (codigo, salida) = if equipo == 0 {
        match tokio::time::timeout(Duration::from_secs(30), tokio::process::Command::new("sh").args(["-c", GUION_GPU]).stdin(Stdio::null()).output()).await {
            Ok(Ok(o)) => (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).to_string()),
            _ => (-1, String::new()),
        }
    } else {
        crate::equipos::ejecutar(e, equipo, GUION_GPU, 30).await
    };
    if codigo != 0 {
        return Err(format!("No se pudo revisar la GPU de ese equipo: {}", salida.lines().last().unwrap_or("sin detalle")));
    }
    Ok(leer_gpu(&salida))
}

// ---------- Órdenes de instalación (fijas) ----------

/// (qué se ve, argumentos de docker, segundos como máximo). `solo_local`: Ollama escucha solo en 127.0.0.1 del equipo
/// (en este servidor siempre; en otro, con «Solo a través de Crewdeck», que llega por un túnel SSH).
/// Open WebUI sigue la misma regla: en la red solo con «Abierto en la red de casa»; si no, en 127.0.0.1:3080 (en este
/// servidor se abre por el intermediario de «Mis apps»; en otro equipo con túnel no se ofrece: `instalar` lo rechaza).
pub(crate) fn pasos_instalar(g: &Gpu, solo_local: bool, webui: bool) -> Vec<(&'static str, Vec<String>, u64)> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let img = imagen_ollama(g);
    let mut v = vec![("Bajando Ollama…", s(&["pull", &img]), 3600)];
    if webui {
        v.push(("Bajando Open WebUI…", s(&["pull", IMAGEN_WEBUI]), 3600));
    }
    v.push(("Preparando los contenedores…", s(&["network", "create", RED]), 60));
    v.push(("Preparando los contenedores…", s(&["rm", "-f", CONT_OLLAMA]), 60));
    let puerto = if solo_local { format!("127.0.0.1:{PUERTO_OLLAMA}:11434") } else { format!("{PUERTO_OLLAMA}:11434") };
    let mut run = s(&["run", "-d", "--name", CONT_OLLAMA, "--restart", "unless-stopped", "--network", RED, "-v", "crewdeck-ollama:/root/.ollama", "-p", &puerto]);
    match g.uso() {
        "nvidia" => run.extend(s(&["--gpus", "all"])),
        "amd" => run.extend(s(&["--device", "/dev/kfd", "--device", "/dev/dri"])),
        _ => {}
    }
    run.extend(s(&["-e", CONTEXTO_OLLAMA]));
    run.push(img);
    v.push(("Arrancando Ollama…", run, 120));
    if webui {
        v.push(("Arrancando Open WebUI…", s(&["rm", "-f", CONT_WEBUI]), 60));
        let p = if solo_local { format!("127.0.0.1:{PUERTO_WEBUI}:8080") } else { format!("{PUERTO_WEBUI}:8080") };
        v.push((
            "Arrancando Open WebUI…",
            s(&["run", "-d", "--name", CONT_WEBUI, "--restart", "unless-stopped", "--network", RED, "-v", "crewdeck-open-webui:/app/backend/data", "-p", &p, "-e", "OLLAMA_BASE_URL=http://crewdeck-ollama:11434", IMAGEN_WEBUI]),
            120,
        ));
    }
    v
}

// ---------- HTTP con Ollama (curl) ----------

fn argumentos_curl(url: &str, metodo: &str, con_cuerpo: bool, segundos: u64) -> Vec<String> {
    let mut a: Vec<String> = ["-sS", "-N", "--connect-timeout", "5", "--max-time"].iter().map(|x| x.to_string()).collect();
    a.push(segundos.to_string());
    a.extend(["-X".to_string(), metodo.to_string()]);
    if con_cuerpo {
        a.extend(["-H", "Content-Type: application/json", "--data-binary", "@-"].iter().map(|x| x.to_string()));
    }
    a.push(url.to_string());
    a
}

fn explicar_curl(codigo: i32, base: &str, err: &str) -> String {
    match codigo {
        6 | 7 => format!("No se pudo conectar con Ollama en {base}"),
        28 => "Ollama tardó demasiado en responder".into(),
        _ => format!("No se pudo hablar con Ollama: {}", err.lines().last().unwrap_or("sin respuesta").chars().take(200).collect::<String>()),
    }
}

fn error_de(v: &Value) -> Option<String> {
    v["error"].as_str().map(|e| format!("Ollama dijo: {}", e.chars().take(300).collect::<String>()))
}

async fn lanzar(base: &str, metodo: &str, ruta: &str, cuerpo: Option<&Value>, segundos: u64) -> Result<tokio::process::Child, String> {
    use tokio::io::AsyncWriteExt;
    let mut h = tokio::process::Command::new("curl")
        .args(argumentos_curl(&format!("{base}{ruta}"), metodo, cuerpo.is_some(), segundos))
        .stdin(if cuerpo.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "Falta curl en el equipo".to_string())?;
    if let (Some(c), Some(mut si)) = (cuerpo, h.stdin.take()) {
        si.write_all(c.to_string().as_bytes()).await.map_err(|x| x.to_string())?;
    }
    Ok(h)
}

/// Una llamada corta: el JSON de la respuesta.
async fn pedir(base: &str, metodo: &str, ruta: &str, cuerpo: Option<&Value>, segundos: u64) -> Result<Value, String> {
    let h = lanzar(base, metodo, ruta, cuerpo, segundos).await?;
    let o = h.wait_with_output().await.map_err(|x| x.to_string())?;
    if !o.status.success() {
        return Err(explicar_curl(o.status.code().unwrap_or(-1), base, &String::from_utf8_lossy(&o.stderr)));
    }
    let t = String::from_utf8_lossy(&o.stdout);
    let v: Value = if t.trim().is_empty() { json!({}) } else { serde_json::from_str(t.trim()).map_err(|_| format!("Eso no parece un Ollama: {}", t.trim().chars().take(120).collect::<String>()))? };
    match error_de(&v) {
        Some(m) => Err(m),
        None => Ok(v),
    }
}

/// Una llamada con respuesta en líneas JSON (`stream: true`). Cada línea va a `f`; una línea con «error» corta.
async fn flujo(base: &str, ruta: &str, cuerpo: &Value, segundos: u64, mut f: impl FnMut(&Value) + Send) -> Result<(), String> {
    use tokio::io::AsyncBufReadExt;
    let mut h = lanzar(base, "POST", ruta, Some(cuerpo), segundos).await?;
    let salida = h.stdout.take().ok_or("sin salida")?;
    let mut l = tokio::io::BufReader::new(salida).lines();
    let mut fallo: Option<String> = None;
    let mut ruido = String::new();
    while let Ok(Some(linea)) = l.next_line().await {
        let Ok(v) = serde_json::from_str::<Value>(linea.trim()) else {
            if ruido.len() < 300 {
                ruido.push_str(linea.trim());
            }
            continue;
        };
        if let Some(m) = error_de(&v) {
            fallo = Some(m);
            break;
        }
        f(&v);
    }
    if let Some(m) = fallo {
        let _ = h.kill().await;
        return Err(m);
    }
    let o = h.wait_with_output().await.map_err(|x| x.to_string())?;
    if !o.status.success() {
        return Err(explicar_curl(o.status.code().unwrap_or(-1), base, &String::from_utf8_lossy(&o.stderr)));
    }
    if !ruido.is_empty() {
        return Err(format!("Ollama no respondió bien: {}", ruido.chars().take(200).collect::<String>()));
    }
    Ok(())
}

fn versiones() -> &'static Mutex<HashMap<String, (Instant, Option<String>)>> {
    static V: OnceLock<Mutex<HashMap<String, (Instant, Option<String>)>>> = OnceLock::new();
    V.get_or_init(Default::default)
}

/// La versión del Ollama de esa dirección (None si no responde). Se guarda 10 s para no preguntar en cada vistazo.
pub(crate) async fn version(base: &str) -> Option<String> {
    if let Some((t, v)) = versiones().lock().unwrap_or_else(|x| x.into_inner()).get(base) {
        if t.elapsed() < Duration::from_secs(10) {
            return v.clone();
        }
    }
    let v = pedir(base, "GET", "/api/version", None, 4).await.ok().and_then(|v| v["version"].as_str().map(|s| s.chars().take(40).collect()));
    {
        let mut m = versiones().lock().unwrap_or_else(|x| x.into_inner());
        // Los túneles cambian de puerto: la caché no crece sin tope (se borra lo de más de un minuto, y a lo sumo 64).
        m.retain(|_, (t, _)| t.elapsed() < Duration::from_secs(60));
        if m.len() >= 64 {
            m.clear();
        }
        m.insert(base.to_string(), (Instant::now(), v.clone()));
    }
    v
}

/// El acceso de «Mis apps» de Open WebUI de ese servidor, si sigue existiendo.
fn acceso_webui(e: &Estado, servidor: i64) -> Option<i64> {
    e.0.datos
        .c()
        .query_row("SELECT a.id FROM ia_servidores s JOIN accesos a ON a.id=s.webui_acceso WHERE s.id=?1", [servidor], |r| r.get(0))
        .ok()
}

/// Open WebUI de este servidor escucha solo en 127.0.0.1: se abre por el intermediario de «Mis apps» (con la sesión de
/// Crewdeck), como un acceso de contenedor compartido que fija quien lo instaló (lo mismo que Forgejo).
fn crear_acceso_webui(e: &Estado, servidor: i64, quien: i64) {
    if acceso_webui(e, servidor).is_some() {
        return;
    }
    let Some(u) = e.0.datos.usuario(quien) else { return };
    if let Ok(a) = crate::accesos::crear_contenedor(e, &u, "Open WebUI", CONT_WEBUI, PUERTO_WEBUI as i64, true) {
        let _ = e.0.datos.c().execute("UPDATE ia_servidores SET webui_acceso=?2 WHERE id=?1", params![servidor, a]);
    }
}

pub(crate) fn olvidar(base: &str) {
    versiones().lock().unwrap_or_else(|x| x.into_inner()).remove(base);
}

/// Los modelos bajados en ese Ollama.
async fn modelos(base: &str) -> Result<Vec<Value>, String> {
    let v = pedir(base, "GET", "/api/tags", None, 10).await?;
    Ok(v["models"]
        .as_array()
        .map(|l| {
            l.iter()
                .filter_map(|m| {
                    let n = m["name"].as_str().or_else(|| m["model"].as_str())?;
                    // Las copias con 64k de contexto de «IA local Claude Code» no son modelos aparte.
                    if n.starts_with("crewdeck-claude-") {
                        return None;
                    }
                    Some(json!({ "nombre": n, "tam": m["size"].as_u64().unwrap_or(0), "familia": m["details"]["family"], "parametros": m["details"]["parameter_size"], "cuantizacion": m["details"]["quantization_level"] }))
                })
                .collect()
        })
        .unwrap_or_default())
}

/// «llama3.2» y «llama3.2:latest» son el mismo modelo.
fn mismo_modelo(a: &str, b: &str) -> bool {
    let n = |x: &str| if x.contains(':') { x.to_string() } else { format!("{x}:latest") };
    n(a) == n(b)
}

// ---------- Turnos de los agentes ----------

/// Junta el texto de un trozo de `/api/chat`. Devuelve true cuando es el último.
pub(crate) fn sumar_trozo(v: &Value, texto: &mut String) -> bool {
    if let Some(c) = v["message"]["content"].as_str() {
        texto.push_str(c);
    }
    v["done"] == true
}

/// Quita el razonamiento que algunos modelos escriben entre `<think>` y `</think>`.
pub(crate) fn quitar_pensamiento(s: &str) -> String {
    let mut r = String::new();
    let mut resto = s;
    while let Some(i) = resto.find("<think>") {
        r.push_str(&resto[..i]);
        match resto[i..].find("</think>") {
            Some(j) => resto = &resto[i + j + "</think>".len()..],
            None => {
                resto = "";
                break;
            }
        }
    }
    r.push_str(resto);
    r.trim().to_string()
}

/// El mensaje de sistema: las reglas generales, las del agente y quién es.
pub(crate) fn mensaje_sistema(nombre: &str, modelo: &str, generales: &str, propias: &str) -> String {
    let mut s = format!(
        "Eres {nombre}, un asistente que corre en un modelo local ({modelo}) dentro de Crewdeck. Conversas en salas de chat con personas y con otros agentes. \
No puedes ejecutar órdenes, ver archivos ni abrir páginas: si te piden algo así, dilo y sugiere pedírselo a otro agente de la sala. Responde breve y claro.\n\n# Reglas generales\n\n{}\n",
        generales.trim()
    );
    if !propias.trim().is_empty() {
        s.push_str(&format!("\n# Tus reglas\n\n{}\n", propias.trim()));
    }
    s
}

/// Lo que hace falta para hablar con un servidor de IA local.
pub(crate) struct Srv {
    id: i64,
    nombre: String,
    url: String,
    equipo: Option<i64>,
    exposicion: Option<String>,
}

impl Srv {
    fn de(v: &Value) -> Srv {
        Srv {
            id: v["id"].as_i64().unwrap_or(0),
            nombre: v["nombre"].as_str().unwrap_or("").into(),
            url: v["url"].as_str().unwrap_or("").into(),
            equipo: v["equipo"].as_i64(),
            exposicion: v["exposicion"].as_str().map(String::from),
        }
    }
    /// El equipo de la tarjeta gráfica, si es otro (no este servidor).
    fn otro_equipo(&self, e: &Estado) -> Option<i64> {
        self.equipo.filter(|q| !crate::ia_equipo::es_este_servidor(e, *q))
    }
}

/// La dirección con la que Crewdeck habla con ese Ollama (la guardada, o el túnel SSH si es «Solo a través de Crewdeck»).
/// Abre el túnel si hace falta: solo para lo que de verdad habla con Ollama (turnos, Probar, bajar, borrar, instalar).
async fn base_de(e: &Estado, s: &Srv) -> Result<String, String> {
    crate::ia_equipo::direccion(e, s.id, &s.url, s.equipo, s.exposicion.as_deref(), true).await
}

/// Si responde: (dirección, versión). `abrir`: las pantallas (lista, estado de los agentes) no abren el túnel ni
/// esperan: si no está abierto, «sin conexión» (el vigilante lo abre en segundo plano).
async fn responde_con(e: &Estado, s: &Srv, abrir: bool) -> Option<(String, String)> {
    let b = crate::ia_equipo::direccion(e, s.id, &s.url, s.equipo, s.exposicion.as_deref(), abrir).await.ok()?;
    let v = version(&b).await?;
    Some((b, v))
}

/// Antes de decir en la sala que no responde, se pregunta otra vez sin la caché, con unos segundos de margen: un «no»
/// guardado hace un momento (p. ej. mientras Ollama verificaba un modelo recién bajado y tardó en contestar) no
/// debe hacer perder el turno a un agente recién creado.
async fn responde_ahora(e: &Estado, s: &Srv) -> bool {
    for i in 0..3 {
        if i > 0 {
            tokio::time::sleep(Duration::from_millis(1500)).await;
        }
        if let Ok(b) = base_de(e, s).await {
            olvidar(&b);
            if version(&b).await.is_some() {
                return true;
            }
        }
    }
    false
}

async fn responde(e: &Estado, s: &Srv) -> Option<(String, String)> {
    let b = base_de(e, s).await.ok()?;
    let v = version(&b).await?;
    Some((b, v))
}

/// Para las rutas: la dirección de un servidor que responde, o 502 con el motivo.
async fn base_api(e: &Estado, v: &Value) -> R<String> {
    let s = Srv::de(v);
    let b = base_de(e, &s).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    Ok(b)
}

struct Config {
    srv: Srv,
    modelo: String,
}

fn config(e: &Estado, agente: i64) -> Option<Config> {
    e.0.datos
        .c()
        .query_row("SELECT s.id, s.nombre, s.url, s.equipo, s.exposicion, a.modelo FROM agentes_ia a JOIN ia_servidores s ON s.id=a.servidor WHERE a.agente=?1", [agente], |r| {
            Ok(Config { srv: Srv { id: r.get(0)?, nombre: r.get(1)?, url: r.get(2)?, equipo: r.get(3)?, exposicion: r.get(4)? }, modelo: r.get(5)? })
        })
        .ok()
}

fn no_responde(e: &Estado, s: &Srv) -> String {
    let donde = if s.exposicion.as_deref() == Some("crewdeck") { "por el túnel SSH".to_string() } else { format!("en {}", s.url) };
    match s.otro_equipo(e) {
        Some(q) if crate::ia_equipo::mac_de(e, q).is_some() => format!("no responde el Ollama «{}» ({donde}). Su equipo se enciende solo cuando le escriben en una sala, o con «Encender» en Ajustes → IA local.", s.nombre),
        Some(_) => format!("no responde el Ollama «{}» ({donde}). ¿Está encendido el equipo? Si escribes su MAC en Ajustes → IA local, Crewdeck lo enciende solo.", s.nombre),
        None => format!("no responde el Ollama «{}» ({donde}). ¿Está encendido el equipo?", s.nombre),
    }
}

/// Si el agente puede responder ya (su Ollama contesta). No enciende nada. El error lo lee la persona.
pub(crate) async fn listo(e: &Estado, agente: i64) -> Result<(), String> {
    let c = config(e, agente).ok_or("no tiene un Ollama asignado: bórralo y créalo otra vez desde Ajustes → IA local")?;
    if responde(e, &c.srv).await.is_none() {
        return Err(no_responde(e, &c.srv));
    }
    Ok(())
}

/// Antes de un turno: si el Ollama no responde y está en otro equipo con MAC, lo enciende (Wake-on-LAN) y espera
/// hasta 2,5 minutos a que responda. `aviso` se llama una vez, al empezar a encender.
pub(crate) async fn preparar(e: &Estado, agente: i64, mut aviso: impl FnMut(&str)) -> Result<(), String> {
    let c = config(e, agente).ok_or("no tiene un Ollama asignado: bórralo y créalo otra vez desde Ajustes → IA local")?;
    if responde(e, &c.srv).await.is_some() || responde_ahora(e, &c.srv).await {
        return Ok(());
    }
    let Some(equipo) = c.srv.otro_equipo(e) else { return Err(no_responde(e, &c.srv)) };
    if crate::ia_equipo::mac_de(e, equipo).is_none() {
        return Err(no_responde(e, &c.srv));
    }
    aviso("Encendiendo el equipo de la IA…");
    encender_y_esperar(e, &c.srv, equipo, "IA local").await
}

/// Manda el paquete de encendido y espera a que el Ollama responda (por la red o por el túnel).
async fn encender_y_esperar(e: &Estado, s: &Srv, equipo: i64, por: &str) -> Result<(), String> {
    let _uso = crate::ia_equipo::en_uso(s.id);
    crate::ia_equipo::encender(e, s.id, equipo, por, false)?;
    crate::ia_equipo::poner_encendiendo(s.id, true);
    let espera = crate::ia_equipo::espera_encender();
    let fin = Instant::now() + espera;
    let r = loop {
        crate::ia_equipo::olvidar_fallo(s.id);
        if let Ok(b) = base_de(e, s).await {
            olvidar(&b);
            if version(&b).await.is_some() {
                break Ok(());
            }
        }
        if Instant::now() >= fin {
            break Err(format!(
                "se mandó encender el equipo de «{}», pero su Ollama no respondió en {} s. ¿Tiene activado Wake-on-LAN en la BIOS y el cable de red puesto?",
                s.nombre,
                espera.as_secs()
            ));
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    };
    crate::ia_equipo::poner_encendiendo(s.id, false);
    r
}

/// Un turno: el texto de la sala (o una pregunta suelta) al modelo. Sin sesión: cada turno lleva su contexto.
pub(crate) async fn turno(e: &Estado, agente: i64, nombre: &str, texto: &str, mut al_paso: impl FnMut(&str) + Send) -> Result<crate::agentes::Turno, String> {
    let c = config(e, agente).ok_or("Este agente no tiene un Ollama asignado")?;
    let _uso = crate::ia_equipo::en_uso(c.srv.id);
    let base = base_de(e, &c.srv).await.map_err(|m| format!("{nombre} no pudo responder: {m}"))?;
    let generales = e.0.datos.ajuste("reglas_generales").unwrap_or_else(|| crate::agentes::PLANTILLA_REGLAS.to_string());
    let sistema = mensaje_sistema(nombre, &c.modelo, &generales, &e.0.datos.reglas_agente(agente));
    let mut cuerpo = json!({
        "model": c.modelo, "stream": true, "keep_alive": "10m",
        "messages": [{ "role": "system", "content": sistema }, { "role": "user", "content": texto }],
    });
    // Tamaño de contexto elegido (ficha o sala): la memoria del modelo; sin elegir, la de su Ollama (8192).
    let ctx = crate::agentes::contexto(agente);
    if ctx > 0 {
        cuerpo["options"] = json!({ "num_ctx": ctx });
    }
    let paso = format!("Pensando con {}", c.modelo);
    al_paso(&paso);
    let inicio = Instant::now();
    let mut dicho = String::new();
    let mut fin: Option<Value> = None;
    let mut escribiendo = false;
    let r = flujo(&base, "/api/chat", &cuerpo, ESPERA_TURNO, |v| {
        if sumar_trozo(v, &mut dicho) {
            fin = Some(v.clone());
        }
        if !escribiendo && !dicho.trim().is_empty() {
            escribiendo = true;
            al_paso("Escribiendo la respuesta");
        }
    })
    .await;
    if let Err(m) = r {
        olvidar(&base);
        return Err(format!("{nombre} no pudo responder: {m}"));
    }
    let Some(f) = fin else {
        return Err(format!("{nombre} no terminó de responder (Ollama cortó la respuesta)"));
    };
    let texto = quitar_pensamiento(&dicho);
    let duracion = f["total_duration"].as_u64().map(|ns| ns / 1_000_000).unwrap_or(inicio.elapsed().as_millis() as u64);
    Ok(crate::agentes::Turno { error: texto.is_empty(), texto: if dicho.trim().is_empty() { "(El modelo no dijo nada)".into() } else { texto }, coste_usd: 0.0, duracion_ms: duracion, sesion: None, pasos: vec![paso], tokens: f["prompt_eval_count"].as_u64().unwrap_or(0) + f["eval_count"].as_u64().unwrap_or(0), consumo: None, etapas: vec![] })
}

/// «Probar» desde Agentes: una pregunta suelta.
pub(crate) async fn preguntar(e: &Estado, agente: i64, nombre: &str, texto: &str) -> Result<crate::agentes::Respuesta, String> {
    let t = turno(e, agente, nombre, texto, |_| {}).await?;
    Ok(crate::agentes::Respuesta { texto: t.texto, coste_usd: 0.0, duracion_ms: t.duracion_ms, error: t.error, aviso: None, tokens: t.tokens })
}

/// Estado del agente en la lista: «funcionando» si su Ollama responde, «sin_conexion» si no. No abre el túnel.
pub(crate) async fn estado_agente(e: &Estado, agente: i64) -> String {
    let Some(c) = config(e, agente) else { return "sin_conexion".into() };
    if responde_con(e, &c.srv, false).await.is_some() { "funcionando".into() } else { "sin_conexion".into() }
}

// ---------- OpenCode con la IA local (63) ----------

/// La dirección del Ollama vista desde el contenedor de un agente. `None`: el que Crewdeck instaló en este servidor,
/// por su red de Docker (no se abre a la red). Uno que solo escucha en 127.0.0.1 de un equipo (o por el túnel SSH)
/// no se alcanza desde el contenedor; otro en la red de casa, por su dirección.
fn base_para_contenedor(e: &Estado, s: &Srv) -> Result<Option<String>, String> {
    let instalado_aqui = s.equipo.is_some_and(|q| crate::ia_equipo::es_este_servidor(e, q))
        && e.0.datos.c().query_row("SELECT instalado FROM ia_servidores WHERE id=?1", [s.id], |r| r.get::<_, bool>(0)).unwrap_or(false);
    if instalado_aqui {
        return Ok(None);
    }
    if s.exposicion.as_deref() == Some("crewdeck") {
        return Err(format!(
            "el Ollama «{}» solo se alcanza por el túnel SSH de Crewdeck y el contenedor de OpenCode no llega ahí. Úsalo con un agente de IA local (Ajustes → IA local) o ábrelo en la red de casa.",
            s.nombre
        ));
    }
    if solo_este_equipo(&s.url) {
        return Err(format!(
            "el Ollama «{}» escucha solo dentro de su equipo ({}) y el contenedor de OpenCode no llega ahí. Instala la IA local desde Ajustes → IA local o usa uno abierto en la red de casa.",
            s.nombre, s.url
        ));
    }
    Ok(Some(s.url.clone()))
}

/// Si la dirección es la del propio equipo (127.0.0.1, localhost, ::1).
fn solo_este_equipo(url: &str) -> bool {
    let resto = url.split("://").nth(1).unwrap_or(url);
    let host = if let Some(r) = resto.strip_prefix('[') { r.split(']').next().unwrap_or("") } else { resto.split([':', '/']).next().unwrap_or("") };
    host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Vincular OpenCode a un Ollama: escribe su configuración y lo anota en `agentes_ia` (así el servidor y el modelo
/// no se quitan mientras lo use). Devuelve el nombre exacto del modelo.
pub(crate) async fn vincular_opencode(e: &Estado, agente: i64, servidor_id: i64, modelo: &str) -> R<String> {
    let s = servidor(e, servidor_id)?;
    let modelo = modelo_bajado(e, &s, modelo.trim()).await?;
    let srv = Srv::de(&s);
    let base = match base_para_contenedor(e, &srv).map_err(|m| error(StatusCode::BAD_REQUEST, &format!("No se puede: {m}")))? {
        Some(b) => b,
        None => {
            crate::salida::acercar_ollama(agente, CONT_OLLAMA, RED).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &format!("No se pudo unir el agente a la red de Ollama: {m}")))?;
            format!("http://{CONT_OLLAMA}:11434")
        }
    };
    let escribir = |ruta: &'static str, v: String| async move { crate::agentes::escribir_archivo(agente, ruta, &v).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m)) };
    escribir(crate::motores::ARCHIVO_OPENCODE, crate::motores::opencode_ia_local(&base, &modelo)).await?;
    escribir(crate::motores::ARCHIVO_PROVEEDOR, crate::motores::PROVEEDOR_IA_LOCAL.to_string()).await?;
    escribir(crate::motores::ARCHIVO_MODELO, format!("crewdeck/{modelo}")).await?;
    e.0.datos
        .c()
        .execute("INSERT INTO agentes_ia (agente,servidor,modelo) VALUES (?1,?2,?3) ON CONFLICT(agente) DO UPDATE SET servidor=excluded.servidor, modelo=excluded.modelo", params![agente, servidor_id, modelo])
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    salida_al_dia(e);
    Ok(modelo)
}

/// Si esa versión de Ollama («0.40.26», «ollama version is 0.14.1»…) ya habla la API de Anthropic.
fn habla_anthropic(version: &str) -> bool {
    let v = version.split_whitespace().last().unwrap_or("").trim_start_matches('v');
    let mut p = v.split(['.', '-']).map(|x| x.parse::<u32>().unwrap_or(0));
    (p.next().unwrap_or(0), p.next().unwrap_or(0)) >= OLLAMA_ANTHROPIC
}

/// La copia del modelo con el contexto que necesita Claude Code (comparte los datos con el original: no ocupa más).
pub(crate) fn modelo_claude(modelo: &str) -> String {
    let limpio: String = modelo.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' { c.to_ascii_lowercase() } else { '-' }).collect();
    format!("crewdeck-claude-{}:{}k", limpio.trim_matches('-'), crate::motores::CONTEXTO_CLAUDE_LOCAL / 1024)
}

/// Vincular «IA local Claude Code» a un Ollama: comprueba que hable la API de Anthropic, crea la copia del modelo con
/// 64k de contexto y escribe en la cuenta del agente la dirección y el modelo (sin clave). Como OpenCode, queda en
/// `agentes_ia` con el modelo original (así no se quita mientras lo use).
pub(crate) async fn vincular_claude(e: &Estado, agente: i64, servidor_id: i64, modelo: &str) -> R<String> {
    let s = servidor(e, servidor_id)?;
    let modelo = modelo_bajado(e, &s, modelo.trim()).await?;
    let srv = Srv::de(&s);
    let host = base_api(e, &s).await?;
    let v = version(&host).await.unwrap_or_default();
    if !habla_anthropic(&v) {
        let como = if s["instalado"].as_bool().unwrap_or(false) { "Vuelve a instalarlo desde Ajustes → IA local para tener la versión nueva." } else { "Actualiza Ollama en ese equipo." };
        return Err(error(StatusCode::CONFLICT, &format!("Ese Ollama ({}) aún no habla la API de Anthropic que usa Claude Code: hace falta la versión 0.14 o posterior. {como}", if v.is_empty() { "versión desconocida".into() } else { v })));
    }
    let base = match base_para_contenedor(e, &srv).map_err(|m| error(StatusCode::BAD_REQUEST, &format!("No se puede: {}", m.replace("OpenCode", "Claude Code"))))? {
        Some(b) => b,
        None => {
            crate::salida::acercar_ollama(agente, CONT_OLLAMA, RED).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &format!("No se pudo unir el agente a la red de Ollama: {m}")))?;
            format!("http://{CONT_OLLAMA}:11434")
        }
    };
    let copia = modelo_claude(&modelo);
    let cuerpo = json!({ "model": copia, "from": modelo, "parameters": { "num_ctx": crate::motores::CONTEXTO_CLAUDE_LOCAL }, "stream": false });
    pedir(&host, "POST", "/api/create", Some(&cuerpo), 300).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &format!("No se pudo preparar el modelo con 64k de contexto: {m}")))?;
    let escribir = |ruta: &'static str, v: String| async move { crate::agentes::escribir_archivo(agente, ruta, &v).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m)) };
    escribir(crate::motores::ARCHIVO_BASE, base).await?;
    escribir(crate::motores::ARCHIVO_MODELO, copia).await?;
    e.0.datos
        .c()
        .execute("INSERT INTO agentes_ia (agente,servidor,modelo) VALUES (?1,?2,?3) ON CONFLICT(agente) DO UPDATE SET servidor=excluded.servidor, modelo=excluded.modelo", params![agente, servidor_id, modelo])
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    salida_al_dia(e);
    Ok(modelo)
}

pub(crate) async fn soltar_claude(e: &Estado, agente: i64) {
    let _ = e.0.datos.c().execute("DELETE FROM agentes_ia WHERE agente=?1", [agente]);
    let _ = crate::agentes::borrar_archivo(agente, crate::motores::ARCHIVO_MODELO).await;
    let _ = crate::agentes::borrar_archivo(agente, crate::motores::ARCHIVO_BASE).await;
    salida_al_dia(e);
}

/// Los Ollama fuera de este servidor que usa algún OpenCode (`host:puerto`), para la lista del proxy de salida.
pub(crate) fn ollamas_para_salida(e: &Estado) -> Vec<String> {
    let ids: Vec<i64> = {
        let c = e.0.datos.c();
        let Ok(mut q) = c.prepare("SELECT DISTINCT servidor FROM agentes_ia") else { return vec![] };
        q.query_map([], |r| r.get(0)).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default()
    };
    let mut v = vec![];
    for id in ids {
        let Ok(s) = servidor(e, id) else { continue };
        if let Ok(Some(b)) = base_para_contenedor(e, &Srv::de(&s)) {
            if let Some(x) = crate::salida::entrada_de_url(&b) {
                if !v.contains(&x) {
                    v.push(x);
                }
            }
        }
    }
    v
}

/// Vuelve a escribir la lista del proxy de salida (motores, lo del usuario y los Ollama de casa).
pub(crate) fn salida_al_dia(e: &Estado) {
    if let Err(m) = crate::salida::escribir_lista(&e.0.config.datos, &e.0.datos, &ollamas_para_salida(e), &crate::apps_agentes::para_salida()) {
        eprintln!("No se pudo escribir la lista de salida de los agentes: {m}");
    }
}

/// OpenCode deja la IA local (desvincular o cambiar a una clave): fuera su configuración y la anotación.
pub(crate) async fn soltar_opencode(e: &Estado, agente: i64) {
    let _ = e.0.datos.c().execute("DELETE FROM agentes_ia WHERE agente=?1", [agente]);
    let _ = crate::agentes::borrar_archivo(agente, crate::motores::ARCHIVO_OPENCODE).await;
}

/// Antes de cada turno de un OpenCode con la IA local: que su Ollama responda (encendiendo su equipo si hace falta,
/// como un agente de IA local) y, en este servidor, que el contenedor siga en la red de Ollama (se pierde si el
/// contenedor se vuelve a crear o se reinstala Ollama). Sin IA local, no hace nada.
pub(crate) async fn preparar_opencode(e: &Estado, agente: i64, aviso: impl FnMut(&str)) -> Result<(), String> {
    let Some(c) = config(e, agente) else { return Ok(()) };
    preparar(e, agente, aviso).await?;
    if base_para_contenedor(e, &c.srv)?.is_none() {
        crate::salida::acercar_ollama(agente, CONT_OLLAMA, RED).await.map_err(|m| format!("no se pudo unir el agente a la red de Ollama: {m}"))?;
    }
    Ok(())
}

/// Lo que se añade a la vista del agente.
pub(crate) fn info_agente(e: &Estado, agente: i64) -> Value {
    e.0.datos
        .c()
        .query_row("SELECT a.servidor, s.nombre, s.url, a.modelo FROM agentes_ia a JOIN ia_servidores s ON s.id=a.servidor WHERE a.agente=?1", [agente], |r| {
            Ok(json!({ "servidor": r.get::<_, i64>(0)?, "servidor_nombre": r.get::<_, String>(1)?, "url": r.get::<_, String>(2)?, "modelo": r.get::<_, String>(3)? }))
        })
        .unwrap_or(Value::Null)
}

// ---------- Datos ----------

fn servidores(e: &Estado) -> Vec<Value> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare("SELECT id,nombre,url,equipo,instalado,gpu,webui,estado,fase,error,creado,exposicion,apagar_min FROM ia_servidores ORDER BY id") else { return vec![] };
    q.query_map([], |r| {
        Ok(json!({ "id": r.get::<_, i64>(0)?, "nombre": r.get::<_, String>(1)?, "url": r.get::<_, String>(2)?, "equipo": r.get::<_, Option<i64>>(3)?,
            "instalado": r.get::<_, i64>(4)? != 0, "gpu": r.get::<_, Option<String>>(5)?, "webui": r.get::<_, i64>(6)? != 0,
            "estado": r.get::<_, String>(7)?, "fase": r.get::<_, Option<String>>(8)?, "error": r.get::<_, Option<String>>(9)?, "creado": r.get::<_, i64>(10)?,
            "exposicion": r.get::<_, Option<String>>(11)?, "apagar_min": r.get::<_, Option<i64>>(12)? }))
    })
    .map(|f| f.flatten().collect())
    .unwrap_or_default()
}

fn servidor(e: &Estado, id: i64) -> R<Value> {
    servidores(e).into_iter().find(|s| s["id"] == id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese servidor de IA local no existe"))
}

fn agentes_de(e: &Estado, servidor: i64) -> Vec<Value> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare("SELECT a.agente, g.nombre, a.modelo FROM agentes_ia a JOIN agentes g ON g.id=a.agente WHERE a.servidor=?1 ORDER BY g.nombre") else { return vec![] };
    q.query_map([servidor], |r| Ok(json!({ "id": r.get::<_, i64>(0)?, "nombre": r.get::<_, String>(1)?, "modelo": r.get::<_, String>(2)? })))
        .map(|f| f.flatten().collect())
        .unwrap_or_default()
}

fn host_equipo(e: &Estado, equipo: i64) -> Option<String> {
    e.0.datos.c().query_row("SELECT host FROM equipos WHERE id=?1", [equipo], |r| r.get(0)).ok()
}

fn poner_estado(e: &Estado, id: i64, estado: &str, fase: Option<&str>, err: Option<&str>) {
    let _ = e.0.datos.c().execute("UPDATE ia_servidores SET estado=?2, fase=?3, error=?4 WHERE id=?1", params![id, estado, fase, err]);
}

fn bajadas() -> &'static Mutex<HashMap<i64, Value>> {
    static B: OnceLock<Mutex<HashMap<i64, Value>>> = OnceLock::new();
    B.get_or_init(Default::default)
}

fn poner_bajada(id: i64, v: Value) {
    bajadas().lock().unwrap_or_else(|x| x.into_inner()).insert(id, v);
}

fn bajada(id: i64) -> Value {
    bajadas().lock().unwrap_or_else(|x| x.into_inner()).get(&id).cloned().unwrap_or(Value::Null)
}

// ---------- API (administradores) ----------

pub async fn lista(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let mut lista = servidores(&e);
    for s in lista.iter_mut() {
        let id = s["id"].as_i64().unwrap_or(0);
        let srv = Srv::de(s);
        let equipo = s["equipo"].as_i64();
        s["equipo_nombre"] = json!(equipo.and_then(|q| crate::complementos::nombre_equipo(&e, q)));
        s["webui_host"] = json!(equipo.filter(|q| *q != 0).and_then(|q| host_equipo(&e, q)));
        s["webui_puerto"] = json!(PUERTO_WEBUI);
        s["webui_acceso"] = json!(acceso_webui(&e, id));
        s["agentes"] = json!(agentes_de(&e, id));
        s["bajando"] = bajada(id);
        let r = if s["estado"] == "lista" { responde_con(&e, &srv, false).await } else { None };
        s["responde"] = json!(r.is_some());
        s["version"] = json!(r.as_ref().map(|x| &x.1));
        s["modelos"] = match &r {
            Some((b, _)) => json!(modelos(b).await.unwrap_or_default()),
            None => json!([]),
        };
        if srv.exposicion.as_deref() == Some("crewdeck") {
            let (abierto, abriendo, error) = crate::ia_equipo::tunel_abierto(id);
            s["tunel"] = json!({ "abierto": abierto, "abriendo": abriendo, "error": error });
        }
        s["energia"] = crate::ia_equipo::vista(&e, id, equipo, s["apagar_min"].as_i64());
    }
    let local = url_local();
    let detectado = if lista.iter().any(|s| s["url"] == local.as_str()) {
        None
    } else {
        version(&local).await.map(|v| json!({ "url": local, "version": v }))
    };
    let sugeridos: Vec<Value> = SUGERIDOS.iter().map(|(m, t, p)| json!({ "modelo": m, "tam": t, "para": p })).collect();
    Ok(Json(json!({ "servidores": lista, "detectado": detectado, "destinos": crate::complementos::destinos(&e), "sugeridos": sugeridos, "puerto_webui": PUERTO_WEBUI, "minutos_apagar": crate::ia_equipo::MINUTOS_APAGAR })))
}

#[derive(Deserialize)]
pub struct QueEquipo {
    #[serde(default)]
    equipo: i64,
}

fn destino(e: &Estado, equipo: i64) -> R<String> {
    crate::complementos::destinos(e)
        .into_iter()
        .find(|d| d["id"] == equipo)
        .and_then(|d| d["nombre"].as_str().map(String::from))
        .ok_or_else(|| error(StatusCode::BAD_REQUEST, "En ese equipo no se puede instalar: elige este servidor o uno vinculado por SSH"))
}

pub async fn gpu(State(e): State<Estado>, h: HeaderMap, Query(q): Query<QueEquipo>) -> R<Json<Value>> {
    admin(&e, &h)?;
    destino(&e, q.equipo)?;
    let g = detectar_gpu(&e, q.equipo).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    Ok(Json(json!({ "gpu": g.clase, "uso": g.uso(), "nombre": g.nombre, "lista": g.lista, "aviso": g.aviso(), "imagen": imagen_ollama(&g) })))
}

#[derive(Deserialize)]
pub struct Instalar {
    equipo: i64,
    #[serde(default)]
    webui: bool,
    /// Solo en otro equipo: «red» (abierto en la red de casa) o «crewdeck» (solo a través de Crewdeck, por túnel SSH).
    #[serde(default)]
    exposicion: String,
    #[serde(default)]
    mi_contrasena: String,
}

pub async fn instalar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Instalar>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let nombre = destino(&e, p.equipo)?;
    // En otro equipo la persona elige cómo se llega a Ollama; en este servidor siempre es 127.0.0.1.
    let exposicion = if p.equipo == 0 {
        None
    } else if crate::ia_equipo::exposicion_valida(p.exposicion.trim()) {
        Some(p.exposicion.trim().to_string())
    } else {
        return Err(error(StatusCode::BAD_REQUEST, "Elige cómo se llega a Ollama en ese equipo: abierto en la red de casa o solo a través de Crewdeck"));
    };
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    if p.webui && exposicion.as_deref() == Some("crewdeck") {
        return Err(error(StatusCode::BAD_REQUEST, "Open WebUI no se instala con «Solo a través de Crewdeck» en otro equipo: quedaría a la vista de la red o sin forma de abrirlo. Usa los modelos desde las salas de Crewdeck, o elige «Abierto en la red de casa»."));
    }
    let url = if p.equipo == 0 {
        url_local()
    } else {
        let host = host_equipo(&e, p.equipo).unwrap_or_default();
        let host = if host.contains(':') { format!("[{host}]") } else { host };
        if exposicion.as_deref() == Some("crewdeck") {
            // Por el túnel: la dirección solo identifica al servidor. Vale cualquier equipo vinculado (Tailscale, titan.casa…).
            format!("http://{host}:{PUERTO_OLLAMA}")
        } else {
            url_valida(&format!("http://{host}:{PUERTO_OLLAMA}")).map_err(|_| error(StatusCode::BAD_REQUEST, "Ese equipo no está en tu red de casa: Crewdeck no podría hablar con su Ollama. Elige «Solo a través de Crewdeck» (por SSH)."))?
        }
    };
    let id = {
        let c = e.0.datos.c();
        let ya: Option<(i64, String, i64)> = c.query_row("SELECT id,estado,instalado FROM ia_servidores WHERE url=?1 OR (instalado=1 AND equipo=?2)", params![url, p.equipo], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).ok();
        match ya {
            Some((_, est, _)) if est == "preparando" => return Err(error(StatusCode::CONFLICT, "Ya se está instalando en ese equipo")),
            Some((_, est, 1)) if est == "lista" => return Err(error(StatusCode::CONFLICT, "Ya está instalado en ese equipo")),
            Some((_, _, 0)) => return Err(error(StatusCode::CONFLICT, "Ya hay un Ollama en ese equipo en la lista: úsalo, o quítalo de la lista antes de instalar otro")),
            Some((id, _, _)) => {
                c.execute("UPDATE ia_servidores SET estado='preparando', fase=NULL, error=NULL, webui=?2, url=?3, exposicion=?4 WHERE id=?1", params![id, p.webui as i64, url, exposicion]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
                id
            }
            None => {
                c.execute(
                    "INSERT INTO ia_servidores (nombre,url,equipo,instalado,webui,estado,creado,exposicion) VALUES (?1,?2,?3,1,?4,'preparando',?5,?6)",
                    params![format!("Ollama en {nombre}"), url, p.equipo, p.webui as i64, crate::datos::ahora(), exposicion],
                )
                .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
                c.last_insert_rowid()
            }
        }
    };
    let como = match exposicion.as_deref() {
        Some("crewdeck") => " (solo a través de Crewdeck)",
        Some(_) => " (abierto en la red de casa)",
        None => "",
    };
    crate::bitacora::anotar(&e, "sistema", &format!("{} mandó instalar Ollama{} en {nombre}{como}", yo.usuario, if p.webui { " y Open WebUI" } else { "" }), json!({ "ia_local": id, "equipo": p.equipo }));
    crate::ia_equipo::cerrar_tunel(id).await;
    tokio::spawn(instalar_trabajo(e.clone(), id, p.equipo, nombre, url, p.webui, exposicion, yo.id));
    Ok((StatusCode::ACCEPTED, Json(json!({ "id": id, "estado": "preparando" }))))
}

#[allow(clippy::too_many_arguments)]
async fn instalar_trabajo(e: Estado, id: i64, equipo: i64, nombre: String, url: String, webui: bool, exposicion: Option<String>, quien: i64) {
    poner_estado(&e, id, "preparando", Some("Revisando la GPU…"), None);
    let g = match detectar_gpu(&e, equipo).await {
        Ok(g) => g,
        Err(m) => {
            poner_estado(&e, id, "error", None, Some(&m));
            return;
        }
    };
    let _ = e.0.datos.c().execute("UPDATE ia_servidores SET gpu=?2 WHERE id=?1", params![id, g.uso()]);
    for (fase, args, seg) in pasos_instalar(&g, equipo == 0 || exposicion.as_deref() == Some("crewdeck"), webui) {
        poner_estado(&e, id, "preparando", Some(fase), None);
        let (codigo, salida) = crate::complementos::docker(&e, equipo, &args, seg).await;
        // «rm -f» de un contenedor que no existe y «network create» de una red que ya existe fallan y no importa.
        let tolerado = matches!(args.first().map(String::as_str), Some("rm") | Some("network"));
        if codigo != 0 && !tolerado {
            let m = crate::complementos::motivo(&salida);
            poner_estado(&e, id, "error", None, Some(&m));
            crate::bitacora::anotar(&e, "sistema", &format!("No se pudo instalar Ollama en {nombre}: {m}"), json!({ "ia_local": id, "equipo": equipo }));
            return;
        }
    }
    poner_estado(&e, id, "preparando", Some("Esperando a que Ollama responda…"), None);
    let srv = Srv { id, nombre: nombre.clone(), url: url.clone(), equipo: Some(equipo), exposicion: exposicion.clone() };
    let mut ultimo_error = None;
    for _ in 0..30 {
        crate::ia_equipo::olvidar_fallo(id);
        let b = match base_de(&e, &srv).await {
            Ok(b) => b,
            Err(m) => {
                ultimo_error = Some(m);
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
        };
        olvidar(&b);
        if version(&b).await.is_some() {
            if webui && equipo == 0 {
                crear_acceso_webui(&e, id, quien);
            }
            poner_estado(&e, id, "lista", None, None);
            crate::bitacora::anotar(&e, "sistema", &format!("Ollama listo en {nombre} ({})", if g.uso() == "cpu" { "sin GPU".to_string() } else { format!("GPU {}", g.uso()) }), json!({ "ia_local": id, "equipo": equipo }));
            return;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let m = match (exposicion.as_deref(), ultimo_error) {
        (Some("crewdeck"), Some(x)) => format!("El contenedor arrancó, pero Crewdeck no llega a Ollama por el túnel SSH: {x}"),
        _ => format!("El contenedor arrancó, pero Ollama no responde en {url}"),
    };
    poner_estado(&e, id, "error", None, Some(&m));
}

// ---------- Al arrancar: los Ollama ya instalados toman los ajustes nuevos ----------

/// ¿Al contenedor le falta un ajuste que hoy se pone al instalar? (`env`: salida de `docker inspect` con sus variables).
fn le_falta_ajuste(env: &str) -> bool {
    !env.contains(CONTEXTO_OLLAMA)
}

/// Los Ollama que instaló Crewdeck y se crearon antes de un ajuste nuevo (el contexto de 8192) se recrean: se quita el
/// contenedor y se crea otra vez con las mismas opciones. Los modelos viven en el volumen y no se pierden; Open WebUI
/// no se toca. Un equipo apagado o sin conexión se deja para el próximo arranque.
pub fn al_arrancar(e: Estado) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(crate::ia_equipo::segundos_env("CREWDECK_IA_RECREAR_SEG", 60))).await;
        let filas: Vec<(i64, String, i64, Option<String>, Option<String>)> = {
            let c = e.0.datos.c();
            let mut st = match c.prepare("SELECT id,nombre,COALESCE(equipo,0),gpu,exposicion FROM ia_servidores WHERE instalado=1 AND estado='lista'") {
                Ok(st) => st,
                Err(_) => return,
            };
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).map(|f| f.flatten().collect()).unwrap_or_default()
        };
        for (id, nombre, equipo, gpu, exposicion) in filas {
            let mirar = ["inspect", "--format", "{{json .Config.Env}}", CONT_OLLAMA].map(String::from);
            let (codigo, env) = crate::complementos::docker(&e, equipo, &mirar, 30).await;
            if codigo != 0 || !le_falta_ajuste(&env) {
                continue;
            }
            let g = Gpu { clase: match gpu.as_deref() { Some("nvidia") => "nvidia", Some("amd") => "amd", _ => "cpu" }, nombre: None, lista: true };
            let solo_local = equipo == 0 || exposicion.as_deref() == Some("crewdeck");
            poner_estado(&e, id, "preparando", Some("Aplicando ajustes nuevos…"), None);
            let mut fallo = None;
            for (_, args, seg) in pasos_instalar(&g, solo_local, false) {
                let (codigo, salida) = crate::complementos::docker(&e, equipo, &args, seg).await;
                if codigo != 0 && !matches!(args[0].as_str(), "rm" | "network" | "pull") {
                    fallo = Some(crate::complementos::motivo(&salida));
                    break;
                }
            }
            match fallo {
                None => {
                    poner_estado(&e, id, "lista", None, None);
                    crate::bitacora::anotar(&e, "sistema", &format!("Ollama de {nombre} recreado con el contexto de 8192 (los modelos se conservan)"), json!({ "ia_local": id, "equipo": equipo }));
                }
                Some(m) => {
                    poner_estado(&e, id, "error", None, Some(&format!("No se pudo recrear Ollama con los ajustes nuevos: {m}. Vuelve a instalarlo.")));
                }
            }
        }
    });
}

#[derive(Deserialize)]
pub struct Agregar {
    #[serde(default)]
    nombre: String,
    url: String,
}

pub async fn agregar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Agregar>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let url = url_valida(&p.url).map_err(|m| error(StatusCode::BAD_REQUEST, m))?;
    let nombre = p.nombre.trim();
    let nombre = if nombre.is_empty() { "Ollama".to_string() } else { nombre.chars().take(40).collect() };
    if nombre.chars().any(char::is_control) {
        return Err(error(StatusCode::BAD_REQUEST, "El nombre no es válido"));
    }
    olvidar(&url);
    let Some(v) = version(&url).await else {
        return Err(error(StatusCode::BAD_GATEWAY, &format!("No contesta un Ollama en {url}")));
    };
    let equipo = (url == url_local()).then_some(0i64);
    let id = {
        let c = e.0.datos.c();
        c.execute("INSERT INTO ia_servidores (nombre,url,equipo,instalado,estado,creado) VALUES (?1,?2,?3,0,'lista',?4)", params![nombre, url, equipo, crate::datos::ahora()])
            .map_err(|_| error(StatusCode::CONFLICT, "Ese Ollama ya está en la lista"))?;
        c.last_insert_rowid()
    };
    crate::bitacora::anotar(&e, "sistema", &format!("{} añadió el Ollama «{nombre}» ({url})", yo.usuario), json!({ "ia_local": id }));
    Ok((StatusCode::CREATED, Json(json!({ "id": id, "nombre": nombre, "url": url, "version": v }))))
}

pub async fn quitar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let s = servidor(&e, id)?;
    if s["estado"] == "preparando" {
        return Err(error(StatusCode::CONFLICT, "Espera a que termine de instalarse"));
    }
    let usan = agentes_de(&e, id);
    if !usan.is_empty() {
        let n: Vec<&str> = usan.iter().filter_map(|a| a["nombre"].as_str()).collect();
        return Err(error(StatusCode::CONFLICT, &format!("Lo usan estos agentes: {}. Bórralos o cámbiales el Ollama antes.", n.join(", "))));
    }
    let instalado = s["instalado"] == true;
    let mut quedan = None;
    if instalado {
        let equipo = s["equipo"].as_i64().unwrap_or(0);
        for c in [CONT_WEBUI, CONT_OLLAMA] {
            let (codigo, salida) = crate::complementos::docker(&e, equipo, &["rm".into(), "-f".into(), c.into()], 60).await;
            // Con el equipo apagado (o sin respuesta) se quita igual de la lista: si se vuelve a instalar ahí,
            // la instalación reemplaza los contenedores viejos (`rm -f` antes de `run`).
            if codigo != 0 && !salida.contains("No such container") && quedan.is_none() {
                quedan = Some(crate::complementos::motivo(&salida));
            }
        }
    }
    if let Some(a) = acceso_webui(&e, id) {
        let _ = e.0.datos.c().execute("DELETE FROM accesos WHERE id=?1", [a]);
    }
    e.0.datos.c().execute("DELETE FROM ia_servidores WHERE id=?1", [id]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo quitar"))?;
    bajadas().lock().unwrap_or_else(|x| x.into_inner()).remove(&id);
    crate::ia_equipo::cerrar_tunel(id).await;
    crate::bitacora::anotar(&e, "sistema", &format!("{} quitó el Ollama «{}»", yo.usuario, s["nombre"].as_str().unwrap_or("")), json!({ "ia_local": id }));
    let aviso = quedan.map(|m| format!("No se pudo hablar con el equipo ({m}): sus contenedores se quedaron allí. Si vuelves a instalar en ese equipo, se reemplazan."));
    Ok(Json(json!({ "id": id, "quitado": true, "volumenes": instalado, "aviso": aviso })))
}

#[derive(Deserialize)]
pub struct Modelo {
    modelo: String,
}

// ---------- Para la búsqueda por significado (70) ----------

/// Los servidores listos (instalados o añadidos), para elegir uno: (id, nombre).
pub(crate) fn servidores_listos(e: &Estado) -> Vec<(i64, String)> {
    servidores(e).into_iter().filter(|s| s["estado"] == "lista").filter_map(|s| Some((s["id"].as_i64()?, s["nombre"].as_str()?.to_string()))).collect()
}

pub(crate) fn nombre_servidor(e: &Estado, id: i64) -> Option<String> {
    servidor(e, id).ok().and_then(|s| s["nombre"].as_str().map(String::from))
}

/// Cómo va la bajada de un modelo en ese servidor (la misma que se ve en Ajustes → IA local).
pub(crate) fn bajada_de(id: i64) -> Option<Value> {
    bajadas().lock().unwrap_or_else(|x| x.into_inner()).get(&id).cloned()
}

/// ¿Tiene ese Ollama el modelo? (Encendiendo su equipo si hace falta, como un turno.)
pub(crate) async fn tiene_modelo(e: &Estado, id: i64, modelo: &str) -> Result<bool, String> {
    let s = servidor(e, id).map_err(|_| "Ese servidor de IA local ya no existe".to_string())?;
    let base = base_de(e, &Srv::de(&s)).await?;
    Ok(modelos(&base).await?.iter().filter_map(|m| m["nombre"].as_str()).any(|n| mismo_modelo(n, modelo)))
}

/// Mandar bajar un modelo, como el botón de Ajustes → IA local (lo mismo: un administrador, con su bitácora).
pub(crate) async fn bajar_para(e: &Estado, h: &HeaderMap, id: i64, modelo: &str) -> R<()> {
    bajar(State(e.clone()), h.clone(), Path(id), Json(Modelo { modelo: modelo.to_string() })).await.map(|_| ())
}

/// Vectores (embeddings) de unos textos con ese Ollama y ese modelo, en el mismo orden.
pub(crate) async fn embeber(e: &Estado, id: i64, modelo: &str, textos: &[String]) -> Result<Vec<Vec<f32>>, String> {
    let s = servidor(e, id).map_err(|_| "Ese servidor de IA local ya no existe".to_string())?;
    let srv = Srv::de(&s);
    let _uso = crate::ia_equipo::en_uso(id);
    let base = base_de(e, &srv).await?;
    let v = pedir(&base, "POST", "/api/embed", Some(&json!({ "model": modelo, "input": textos, "keep_alive": "10m" })), 300).await?;
    let l = v["embeddings"].as_array().ok_or("Ollama no devolvió vectores (¿está bajado el modelo de búsqueda?)")?;
    l.iter()
        .map(|x| x.as_array().map(|a| a.iter().filter_map(|n| n.as_f64()).map(|n| n as f32).collect::<Vec<f32>>()).filter(|a| !a.is_empty()).ok_or_else(|| "Un vector vino vacío".to_string()))
        .collect()
}

pub async fn bajar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Modelo>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let s = servidor(&e, id)?;
    let modelo = p.modelo.trim().to_string();
    if !modelo_valido(&modelo) {
        return Err(error(StatusCode::BAD_REQUEST, "Ese nombre de modelo no es válido (por ejemplo: llama3.2:3b)"));
    }
    let url = base_api(&e, &s).await?;
    if version(&url).await.is_none() {
        return Err(error(StatusCode::BAD_GATEWAY, "Ese Ollama no responde ahora"));
    }
    {
        let mut b = bajadas().lock().unwrap_or_else(|x| x.into_inner());
        if b.get(&id).is_some_and(|x| x["estado"] == "bajando") {
            return Err(error(StatusCode::CONFLICT, "Ya se está bajando un modelo en ese Ollama: espera a que termine"));
        }
        b.insert(id, json!({ "modelo": modelo, "estado": "bajando", "fase": "Empezando…", "completado": 0, "total": 0 }));
    }
    crate::bitacora::anotar(&e, "sistema", &format!("{} mandó bajar el modelo {modelo} en «{}»", yo.usuario, s["nombre"].as_str().unwrap_or("")), json!({ "ia_local": id }));
    let e2 = e.clone();
    let m2 = modelo.clone();
    tokio::spawn(async move {
        // Mientras baja, el equipo no se apaga solo.
        let _uso = crate::ia_equipo::en_uso(id);
        let mut ultimo = Instant::now() - Duration::from_secs(5);
        let r = flujo(&url, "/api/pull", &json!({ "model": m2, "name": m2, "stream": true }), 6 * 3600, |v| {
            // Se apunta como mucho cuatro veces por segundo.
            if ultimo.elapsed() < Duration::from_millis(250) && v["status"] != "success" {
                return;
            }
            ultimo = Instant::now();
            let fase: String = v["status"].as_str().unwrap_or("").chars().take(80).collect();
            poner_bajada(id, json!({ "modelo": m2, "estado": "bajando", "fase": fase, "completado": v["completed"].as_u64().unwrap_or(0), "total": v["total"].as_u64().unwrap_or(0) }));
        })
        .await;
        let nombre = servidor(&e2, id).ok().and_then(|s| s["nombre"].as_str().map(String::from)).unwrap_or_default();
        match r {
            Ok(()) => {
                poner_bajada(id, json!({ "modelo": m2, "estado": "lista" }));
                crate::bitacora::anotar(&e2, "sistema", &format!("Modelo {m2} bajado en «{nombre}»"), json!({ "ia_local": id }));
            }
            Err(m) => {
                poner_bajada(id, json!({ "modelo": m2, "estado": "error", "error": m }));
                crate::bitacora::anotar(&e2, "sistema", &format!("No se pudo bajar {m2} en «{nombre}»: {m}"), json!({ "ia_local": id }));
            }
        }
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "modelo": modelo, "estado": "bajando" }))))
}

pub async fn borrar_modelo(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Query(p): Query<Modelo>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let s = servidor(&e, id)?;
    let modelo = p.modelo.trim().to_string();
    if !modelo_valido(&modelo) {
        return Err(error(StatusCode::BAD_REQUEST, "Ese nombre de modelo no es válido"));
    }
    let usan: Vec<String> = agentes_de(&e, id).into_iter().filter(|a| a["modelo"].as_str().is_some_and(|m| mismo_modelo(m, &modelo))).filter_map(|a| a["nombre"].as_str().map(String::from)).collect();
    if !usan.is_empty() {
        return Err(error(StatusCode::CONFLICT, &format!("Lo usan estos agentes: {}. Cámbiales el modelo o bórralos antes.", usan.join(", "))));
    }
    let base = base_api(&e, &s).await?;
    pedir(&base, "DELETE", "/api/delete", Some(&json!({ "model": modelo, "name": modelo })), 30).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} borró el modelo {modelo} de «{}»", yo.usuario, s["nombre"].as_str().unwrap_or("")), json!({ "ia_local": id }));
    Ok(Json(json!({ "modelo": modelo, "borrado": true })))
}

/// Comprueba que el modelo está bajado en ese servidor. Devuelve el nombre tal como lo tiene Ollama.
async fn modelo_bajado(e: &Estado, s: &Value, modelo: &str) -> R<String> {
    if !modelo_valido(modelo) {
        return Err(error(StatusCode::BAD_REQUEST, "Ese nombre de modelo no es válido"));
    }
    if s["estado"] != "lista" {
        return Err(error(StatusCode::CONFLICT, "Ese Ollama aún no está listo"));
    }
    let base = base_api(e, s).await?;
    let l = modelos(&base).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    l.iter()
        .filter_map(|m| m["nombre"].as_str())
        .find(|n| mismo_modelo(n, modelo))
        .map(String::from)
        .ok_or_else(|| error(StatusCode::BAD_REQUEST, &format!("El modelo {modelo} no está bajado en ese Ollama")))
}

#[derive(Deserialize)]
pub struct NuevoAgente {
    servidor: i64,
    modelo: String,
    nombre: String,
    #[serde(default)]
    salas: Vec<i64>,
}

pub async fn crear_agente(State(e): State<Estado>, h: HeaderMap, Json(p): Json<NuevoAgente>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let nombre = p.nombre.trim();
    if !nombre_agente_valido(nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "El nombre debe tener de 1 a 32 caracteres: letras, números, espacio, punto o guion"));
    }
    let s = servidor(&e, p.servidor)?;
    let modelo = modelo_bajado(&e, &s, p.modelo.trim()).await?;
    for sala in &p.salas {
        if e.0.datos.c().query_row("SELECT 1 FROM salas WHERE id=?1", [sala], |_| Ok(())).is_err() {
            return Err(error(StatusCode::BAD_REQUEST, "Una de las salas ya no existe"));
        }
    }
    let id = e.0.datos.crear_agente(nombre, TIPO).map_err(|_| error(StatusCode::CONFLICT, "Ya hay un agente con ese nombre"))?;
    {
        let c = e.0.datos.c();
        if c.execute("INSERT INTO agentes_ia (agente,servidor,modelo) VALUES (?1,?2,?3)", params![id, p.servidor, modelo]).is_err() {
            drop(c);
            e.0.datos.borrar_agente(id);
            return Err(error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"));
        }
        for sala in &p.salas {
            // Como un agente nuevo en la sala: empieza a leer desde ahora (con los últimos mensajes como contexto).
            let max: i64 = c.query_row("SELECT COALESCE(MAX(id),0) FROM mensajes WHERE sala=?1", [sala], |r| r.get(0)).unwrap_or(0);
            let orden: i64 = c.query_row("SELECT COALESCE(MAX(orden),-1)+1 FROM sala_agente WHERE sala=?1", [sala], |r| r.get(0)).unwrap_or(0);
            let _ = c.execute("INSERT OR IGNORE INTO sala_agente(sala,agente,orden,visto) VALUES(?1,?2,?3,?4)", params![sala, id, orden, max]);
        }
    }
    crate::bitacora::anotar(&e, "sistema", &format!("{} creó el agente de IA local «{nombre}» con {modelo}", yo.usuario), json!({ "agente": id, "ia_local": p.servidor }));
    salida_al_dia(&e);
    let f = crate::api::fila(&e, id)?;
    Ok((StatusCode::CREATED, Json(crate::api::vista_agente(&e, f).await)))
}

pub async fn cambiar_agente(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Modelo>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let f = crate::api::fila(&e, id)?;
    if !es_local(&f.tipo) {
        return Err(error(StatusCode::BAD_REQUEST, "Ese agente no es de IA local"));
    }
    let servidor_id = info_agente(&e, id)["servidor"].as_i64().ok_or_else(|| error(StatusCode::CONFLICT, "Ese agente no tiene un Ollama asignado"))?;
    let s = servidor(&e, servidor_id)?;
    let modelo = modelo_bajado(&e, &s, p.modelo.trim()).await?;
    e.0.datos.c().execute("UPDATE agentes_ia SET modelo=?2 WHERE agente=?1", params![id, modelo]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} cambió el modelo de «{}» a {modelo}", yo.usuario, f.nombre), json!({ "agente": id }));
    Ok(Json(crate::api::vista_agente(&e, f).await))
}

#[derive(Deserialize)]
pub struct CambioServidor {
    /// Minutos sin usar la IA antes de apagar su equipo: 15, 30 o 60; 0 o nada = no apagar.
    #[serde(default)]
    apagar_min: Option<i64>,
}

/// Cambiar el apagado automático del equipo de la IA (nunca este servidor).
pub async fn cambiar_servidor(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<CambioServidor>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let s = servidor(&e, id)?;
    let srv = Srv::de(&s);
    let min = p.apagar_min.filter(|m| *m != 0);
    if let Some(m) = min {
        if !crate::ia_equipo::minutos_validos(m) {
            return Err(error(StatusCode::BAD_REQUEST, "Elige 15, 30 o 60 minutos"));
        }
        let Some(equipo) = srv.otro_equipo(&e) else {
            return Err(error(StatusCode::BAD_REQUEST, "Este servidor no se apaga desde la IA local: solo el equipo de la tarjeta gráfica, si es otro"));
        };
        crate::ia_equipo::comprobar_apagado(&e, equipo).await.map_err(|m| error(StatusCode::CONFLICT, &m))?;
    }
    e.0.datos.c().execute("UPDATE ia_servidores SET apagar_min=?2 WHERE id=?1", params![id, min]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    let texto = match min {
        Some(m) => format!("{} activó apagar el equipo de «{}» tras {m} minutos sin usar la IA", yo.usuario, srv.nombre),
        None => format!("{} quitó el apagado automático del equipo de «{}»", yo.usuario, srv.nombre),
    };
    crate::bitacora::anotar(&e, "sistema", &texto, json!({ "ia_local": id }));
    Ok(Json(json!({ "id": id, "apagar_min": min })))
}

#[derive(Deserialize)]
pub struct OrdenEnergia {
    accion: String,
    /// Apagar: el nombre del equipo, escrito a mano (como en Energía).
    #[serde(default)]
    confirmar: String,
}

/// Botones «Encender» y «Apagar» de la tarjeta (la web pide confirmación antes).
pub async fn energia(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<OrdenEnergia>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let s = servidor(&e, id)?;
    let srv = Srv::de(&s);
    let Some(equipo) = srv.otro_equipo(&e) else {
        return Err(error(StatusCode::BAD_REQUEST, "Este servidor no se enciende ni se apaga desde la IA local"));
    };
    let por = format!("{} (IA local)", yo.usuario);
    match p.accion.as_str() {
        "encender" => {
            if crate::ia_equipo::mac_de(&e, equipo).is_none() {
                return Err(error(StatusCode::CONFLICT, "Crewdeck no sabe la MAC de su equipo: escríbela en la tarjeta"));
            }
            // El paquete sale ya; la espera sigue en segundo plano y la tarjeta muestra «Encendiendo…».
            crate::ia_equipo::encender(&e, id, equipo, &por, true).map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
            let e2 = e.clone();
            tokio::spawn(async move {
                let _ = encender_y_esperar(&e2, &srv, equipo, "").await;
            });
            Ok(Json(json!({ "ok": true, "mensaje": "Enviado el aviso de encendido. Si el equipo tiene activado Wake-on-LAN, arrancará en un momento." })))
        }
        "apagar" => {
            if crate::ia_equipo::vista(&e, id, Some(equipo), None)["en_uso"] == true {
                return Err(error(StatusCode::CONFLICT, "Ahora mismo lo está usando un agente o se está bajando un modelo: espera a que termine"));
            }
            let nombre = crate::complementos::nombre_equipo(&e, equipo).unwrap_or_default();
            if !p.confirmar.trim().eq_ignore_ascii_case(&nombre) {
                return Err(error(StatusCode::PRECONDITION_REQUIRED, &format!("Para apagar, escribe el nombre del equipo ({nombre})")));
            }
            crate::ia_equipo::apagar(&e, id, equipo, &por).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
            crate::telegram::avisar_admins(&e, &format!("{nombre} se está apagando (lo pidió {} desde IA local)", yo.usuario));
            Ok(Json(json!({ "ok": true, "mensaje": format!("{nombre} se está apagando") })))
        }
        _ => Err(error(StatusCode::BAD_REQUEST, "La acción debe ser encender o apagar")),
    }
}

#[cfg(test)]
mod pruebas {
    #[test]
    fn opencode_no_llega_a_127() {
        for u in ["http://127.0.0.1:11434", "http://localhost:11434", "http://[::1]:11434", "http://127.0.0.2:8080/"] {
            assert!(super::solo_este_equipo(u), "{u}");
        }
        for u in ["http://192.168.0.50:11434", "http://nas-casa:11434", "http://[fd00::5]:11434"] {
            assert!(!super::solo_este_equipo(u), "{u}");
        }
    }

    use super::*;

    #[test]
    fn direcciones() {
        assert_eq!(url_valida(" http://192.168.0.20:11434/ ").as_deref(), Ok("http://192.168.0.20:11434"));
        assert_eq!(url_valida("HTTP://Titan.local:11434").as_deref(), Ok("http://titan.local:11434"));
        assert_eq!(url_valida("http://localhost").as_deref(), Ok("http://localhost"));
        assert_eq!(url_valida("http://[fd00::5]:11434").as_deref(), Ok("http://[fd00::5]:11434"));
        assert!(url_valida("https://10.0.0.2:443").is_ok());
        for malo in ["", "ftp://x", "192.168.0.2:11434", "http://", "http://8.8.8.8:11434", "http://ollama.com", "http://x/api", "http://x?y", "http://a@b", "http://x:0", "http://x:99999", "http://x:1a", "http://-x", "http://x y", "http://[2001:db8::1]:1", "http://x'$(reboot)'", "http://[fd00::1", "http://[zz]"] {
            assert!(url_valida(malo).is_err(), "{malo}");
        }
        assert!(url_valida(&format!("http://{}", "a".repeat(MAX_URL))).is_err());
    }

    #[test]
    fn modelos_validos() {
        for bien in ["llama3.2:3b", "qwen2.5-coder:7b", "hf.co/bartowski/Llama-3.2-1B-Instruct-GGUF:Q4_K_M", "gemma3"] {
            assert!(modelo_valido(bien), "{bien}");
        }
        for malo in ["", "/etc", "../x", "a..b", "-x", ":x", "a b", "a;b", "a'b", "a\nb", &"a".repeat(151)] {
            assert!(!modelo_valido(malo), "{malo}");
        }
        assert!(mismo_modelo("llama3.2", "llama3.2:latest") && mismo_modelo("a:1b", "a:1b") && !mismo_modelo("a:1b", "a:3b"));
    }

    #[test]
    fn deteccion_de_gpu() {
        let g = leer_gpu("dev=/dev/nvidia0\ndev=/dev/dri\nnvidia=NVIDIA GeForce RTX 3060, 12288 MiB\nruntime=nvidia\n");
        assert_eq!((g.clase, g.uso(), g.nombre.as_deref()), ("nvidia", "nvidia", Some("NVIDIA GeForce RTX 3060, 12288 MiB")));
        assert!(g.aviso().is_none());
        let g = leer_gpu("dev=/dev/nvidia0\n");
        assert_eq!((g.clase, g.uso()), ("nvidia", "cpu"));
        assert!(g.aviso().unwrap().contains("NVIDIA Container Toolkit"));
        let g = leer_gpu("dev=/dev/kfd\ndev=/dev/dri\n");
        assert_eq!((g.clase, g.uso()), ("amd", "amd"));
        assert_eq!(imagen_ollama(&g), format!("ollama/ollama:{VERSION_OLLAMA}-rocm"));
        assert_eq!(leer_gpu("dev=/dev/kfd\n").uso(), "cpu");
        let g = leer_gpu("dev=/dev/dri\n");
        assert_eq!((g.clase, g.uso()), ("cpu", "cpu"));
        assert_eq!(imagen_ollama(&g), format!("ollama/ollama:{VERSION_OLLAMA}"));
        assert_eq!(leer_gpu("").clase, "cpu");
        assert!(GUION_GPU.contains("nvidia-smi") && GUION_GPU.contains("/dev/kfd") && GUION_GPU.contains("runtime=nvidia"));
    }

    #[test]
    fn ordenes_fijas() {
        let nv = Gpu { clase: "nvidia", nombre: None, lista: true };
        let p = pasos_instalar(&nv, true, false);
        assert_eq!(p[0].1, vec!["pull".to_string(), format!("ollama/ollama:{VERSION_OLLAMA}")]);
        let run = &p.iter().find(|x| x.1[0] == "run").unwrap().1;
        assert!(run.windows(2).any(|w| w == ["--gpus", "all"]) && run.windows(2).any(|w| w == ["-p", "127.0.0.1:11434:11434"]));
        assert!(!p.iter().any(|x| x.1.contains(&IMAGEN_WEBUI.to_string())));
        let amd = Gpu { clase: "amd", nombre: None, lista: true };
        let p = pasos_instalar(&amd, false, true);
        let runs: Vec<&Vec<String>> = p.iter().filter(|x| x.1[0] == "run").map(|x| &x.1).collect();
        assert_eq!(runs.len(), 2);
        assert!(runs[0].windows(2).any(|w| w == ["--device", "/dev/kfd"]) && runs[0].windows(2).any(|w| w == ["-p", "11434:11434"]) && runs[0].last().unwrap().ends_with("-rocm"));
        assert!(runs[1].contains(&"OLLAMA_BASE_URL=http://crewdeck-ollama:11434".to_string()) && runs[1].contains(&"3080:8080".to_string()));
        let cpu = leer_gpu("");
        let p = pasos_instalar(&cpu, true, true);
        assert!(!p.iter().any(|x| x.1.contains(&"--gpus".to_string()) || x.1.contains(&"--device".to_string())));
        assert!(p.iter().all(|(_, a, _)| a.iter().all(|x| !x.contains('\'') && !x.contains('\n') && !x.contains(';'))));
        assert_eq!(p.iter().filter(|x| x.1[0] == "pull").count(), 2);
        let run = &p.iter().find(|x| x.1[0] == "run").unwrap().1;
        assert!(run.windows(2).any(|w| w == ["-e", "OLLAMA_CONTEXT_LENGTH=8192"]), "Ollama con contexto de 8192");
        assert!(le_falta_ajuste(r#"["PATH=/usr/bin","OLLAMA_HOST=0.0.0.0:11434"]"#));
        assert!(!le_falta_ajuste(r#"["OLLAMA_CONTEXT_LENGTH=8192","PATH=/usr/bin"]"#));
        // Solo para este equipo (aquí, o «Solo a través de Crewdeck»): Open WebUI tampoco queda en la red.
        let w = p.iter().find(|x| x.1[0] == "run" && x.1.contains(&CONT_WEBUI.to_string())).unwrap();
        assert!(w.1.contains(&"127.0.0.1:3080:8080".to_string()) && w.1.contains(&IMAGEN_WEBUI.to_string()));
        assert!(IMAGEN_WEBUI.ends_with(":v0.14.3"));
    }

    #[test]
    fn curl_sin_nada_de_la_persona() {
        let a = argumentos_curl("http://127.0.0.1:11434/api/chat", "POST", true, 900);
        assert_eq!(a.last().unwrap(), "http://127.0.0.1:11434/api/chat");
        assert!(a.windows(2).any(|w| w == ["--data-binary", "@-"]) && a.windows(2).any(|w| w == ["--max-time", "900"]));
        assert!(!argumentos_curl("http://x", "GET", false, 4).contains(&"--data-binary".to_string()));
        assert!(explicar_curl(7, "http://x:11434", "").contains("No se pudo conectar"));
    }

    #[test]
    fn flujo_del_chat() {
        let mut t = String::new();
        let lineas = [r#"{"message":{"role":"assistant","content":"<think>pienso"},"done":false}"#, r#"{"message":{"content":" mucho</think>Hola"},"done":false}"#, r#"{"message":{"content":", Lucas."},"done":true,"total_duration":2500000000}"#];
        let mut fin = None;
        for l in lineas {
            let v: Value = serde_json::from_str(l).unwrap();
            if sumar_trozo(&v, &mut t) {
                fin = Some(v);
            }
        }
        assert_eq!(quitar_pensamiento(&t), "Hola, Lucas.");
        assert_eq!(fin.unwrap()["total_duration"].as_u64().unwrap() / 1_000_000, 2500);
        assert_eq!(quitar_pensamiento("a<think>x</think>b<think>y</think> c "), "ab c");
        assert_eq!(quitar_pensamiento("<think>sin cerrar"), "");
        assert_eq!(error_de(&json!({ "error": "model 'x' not found" })).unwrap(), "Ollama dijo: model 'x' not found");
        assert!(error_de(&json!({ "done": true })).is_none());
    }

    #[test]
    fn sistema_con_reglas() {
        let s = mensaje_sistema("Lumi", "llama3.2:3b", "- Trato cercano.", "");
        assert!(s.starts_with("Eres Lumi") && s.contains("llama3.2:3b") && s.contains("No puedes ejecutar órdenes") && s.contains("- Trato cercano.") && !s.contains("# Tus reglas"));
        assert!(mensaje_sistema("Lumi", "m", "g", "Habla de recetas").contains("# Tus reglas\n\nHabla de recetas"));
        assert!(es_local("ollama") && !es_local("claude") && !crate::agentes::tipo_valido(TIPO));
        assert!(habla_anthropic("0.40.26") && habla_anthropic("ollama version is 0.14.0") && habla_anthropic("1.0.0") && !habla_anthropic("0.12.6") && !habla_anthropic(""));
        assert_eq!(modelo_claude("qwen2.5-coder:7b"), "crewdeck-claude-qwen2.5-coder-7b:64k");
        assert_eq!(modelo_claude("hf.co/Org/Modelo:Q4_K_M"), "crewdeck-claude-hf.co-org-modelo-q4_k_m:64k");
        assert!(SUGERIDOS.iter().all(|(m, _, _)| modelo_valido(m)));
    }
}
