//! Fase 3, E4: Telegram (DISENO §5.11). El administrador pega el token de su bot y vincula su chat con un código.
//! Avisos de aprobaciones con botones; aprobar pide el PIN de Telegram de esa persona (lo peligroso, solo en la web).
//! Se habla con la API de Telegram con `curl`, pasándole la configuración por la entrada estándar: el token nunca
//! aparece en la lista de procesos ni en el registro.

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Sube cada vez que cambia el token: el bucle de lectura viejo se para solo.
static GENERACION: AtomicU64 = AtomicU64::new(0);
/// código de vinculación → (usuario, caduca).
static CODIGOS: Mutex<Option<HashMap<String, (i64, Instant)>>> = Mutex::new(None);
/// chat → (aprobación esperando el PIN, caduca, intentos).
static ESPERA_PIN: Mutex<Option<HashMap<i64, (i64, Instant, u8)>>> = Mutex::new(None);

const CADUCA_CODIGO: Duration = Duration::from_secs(10 * 60);
const CADUCA_PIN: Duration = Duration::from_secs(2 * 60);

fn con<T: Default, X>(m: &Mutex<Option<T>>, f: impl FnOnce(&mut T) -> X) -> X {
    let mut g = m.lock().unwrap_or_else(|x| x.into_inner());
    f(g.get_or_insert_with(T::default))
}

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS telegram_chats (
           usuario INTEGER PRIMARY KEY REFERENCES usuarios(id) ON DELETE CASCADE,
           chat INTEGER NOT NULL UNIQUE, nombre TEXT, pin TEXT, vinculado INTEGER NOT NULL);
         -- ID de Telegram autorizado de cada administrador: Telegram garantiza quién escribe, así que vincula sin código.
         CREATE TABLE IF NOT EXISTS telegram_ids (
           usuario INTEGER PRIMARY KEY REFERENCES usuarios(id) ON DELETE CASCADE, id INTEGER NOT NULL UNIQUE);",
    )
}

// ---------- Token y API ----------

fn archivo_token(e: &Estado) -> std::path::PathBuf {
    e.0.config.datos.join("secretos").join("telegram")
}

fn token(e: &Estado) -> Option<String> {
    std::fs::read_to_string(archivo_token(e)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Formato de un token de bot: «123456789:ABC…».
fn token_valido(t: &str) -> bool {
    let Some((id, resto)) = t.split_once(':') else { return false };
    (5..=15).contains(&id.len()) && id.chars().all(|c| c.is_ascii_digit()) && (30..=60).contains(&resto.len()) && resto.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn base() -> String {
    std::env::var("CREWDECK_TELEGRAM_API").ok().filter(|u| u.starts_with("http")).unwrap_or_else(|| "https://api.telegram.org".into())
}

/// Cadena para el archivo de configuración de curl (entre comillas, con \ y " escapados).
fn citar(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r"))
}

/// Llama a un método de la API del bot. Devuelve `result` si `ok`.
async fn llamar(token: &str, metodo: &str, cuerpo: &Value, segundos: u64) -> Result<Value, String> {
    use tokio::io::AsyncWriteExt;
    let conf = format!(
        "url = {}\nheader = \"Content-Type: application/json\"\ndata-binary = {}\nsilent\nshow-error\nmax-time = {}\n",
        citar(&format!("{}/bot{}/{}", base(), token, metodo)),
        citar(&cuerpo.to_string()),
        segundos
    );
    let mut h = tokio::process::Command::new("curl")
        .args(["-K", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "Falta curl en el equipo".to_string())?;
    if let Some(mut si) = h.stdin.take() {
        si.write_all(conf.as_bytes()).await.map_err(|x| x.to_string())?;
    }
    let o = h.wait_with_output().await.map_err(|x| x.to_string())?;
    let v: Value = serde_json::from_slice(&o.stdout).map_err(|_| {
        let err = String::from_utf8_lossy(&o.stderr);
        // Nunca repetir la URL (lleva el token): solo la causa.
        let m = err.lines().last().unwrap_or("sin respuesta").replace(token, "[token]");
        format!("No se pudo hablar con Telegram: {m}")
    })?;
    if v["ok"] == true {
        Ok(v["result"].clone())
    } else {
        Err(format!("Telegram respondió: {}", v["description"].as_str().unwrap_or("error")))
    }
}

/// Manda un mensaje en el idioma de quien está en ese chat (el texto y los botones van en español y se traducen).
async fn enviar(e: &Estado, token: &str, chat: i64, texto: &str, botones: Option<Value>) -> Result<Value, String> {
    let idioma = idioma_chat(e, chat);
    let mut c = json!({ "chat_id": chat, "text": crate::idiomas::traducir(&idioma, texto), "disable_web_page_preview": true });
    if let Some(mut b) = botones {
        for fila in b.as_array_mut().into_iter().flatten() {
            for x in fila.as_array_mut().into_iter().flatten() {
                if let Some(t) = x["text"].as_str() {
                    x["text"] = json!(crate::idiomas::traducir(&idioma, t));
                }
            }
        }
        c["reply_markup"] = json!({ "inline_keyboard": b });
    }
    llamar(token, "sendMessage", &c, 30).await
}

// ---------- Avisos ----------

/// Chats vinculados de administradores.
fn chats_admin(e: &Estado) -> Vec<(i64, i64)> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare("SELECT t.usuario, t.chat FROM telegram_chats t JOIN usuarios u ON u.id=t.usuario WHERE u.rol='administrador'") else { return vec![] };
    let v = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
    v
}

/// Token y chats de administradores, para mandarlos cifrados al vigilante (M7). Nunca sale de otra forma.
pub(crate) fn para_vigilante(e: &Estado) -> Option<(String, Vec<i64>)> {
    let t = token(e)?;
    let chats: Vec<i64> = chats_admin(e).into_iter().map(|x| x.1).collect();
    (!chats.is_empty()).then_some((t, chats))
}

/// Aviso de texto a todos los administradores vinculados (monitoreo).
pub fn avisar_admins(e: &Estado, texto: &str) {
    let Some(t) = token(e) else { return };
    let chats = chats_admin(e);
    if chats.is_empty() {
        return;
    }
    let texto = texto.to_string();
    let e2 = e.clone();
    tokio::spawn(async move {
        for (_, chat) in chats {
            if let Err(m) = enviar(&e2, &t, chat, &texto, None).await {
                eprintln!("Telegram: no se pudo avisar: {m}");
            }
        }
    });
}

/// Como `avisar_admins`, pero esperando a que salga (al detener Crewdeck no quedan tareas en marcha).
pub async fn avisar_admins_esperando(e: &Estado, texto: &str) {
    let Some(t) = token(e) else { return };
    for (_, chat) in chats_admin(e) {
        if let Err(m) = enviar(e, &t, chat, texto, None).await {
            eprintln!("Telegram: no se pudo avisar: {m}");
        }
    }
}

/// Nueva aprobación: aviso con botones a cada administrador vinculado.
pub fn avisar_aprobacion(e: &Estado, a: &Value) {
    let Some(t) = token(e) else { return };
    let chats = chats_admin(e);
    if chats.is_empty() {
        return;
    }
    let id = a["id"].as_i64().unwrap_or(0);
    let crudos: Vec<&str> = a["comandos"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
    let comandos: Vec<String> = crudos
        .iter()
        .map(|c| {
            let ps = pasos(c);
            if ps.len() < 2 {
                return format!("  $ {c}");
            }
            ps.iter().enumerate().map(|(i, (op, t))| if i == 0 { format!("  $ {t}") } else { format!("      {op} {t}") }).collect::<Vec<_>>().join("\n")
        })
        .collect();
    let mut progs: Vec<String> = vec![];
    for c in &crudos {
        for (_, t) in pasos(c) {
            if let Some(p) = programa(&t) {
                if !progs.contains(&p) {
                    progs.push(p);
                }
            }
        }
    }
    let peligros: Vec<&str> = a["peligros"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
    let mut texto = format!(
        "{} pide comandos en {}\nMotivo: {}\n\n{}",
        a["agente"]["nombre"].as_str().unwrap_or("?"),
        a["equipo"]["nombre"].as_str().unwrap_or("?"),
        a["motivo"].as_str().unwrap_or(""),
        comandos.join("\n")
    );
    if !progs.is_empty() {
        texto.push_str(&format!("\n\n{}: {}", if progs.len() == 1 { "Programa" } else { "Programas" }, progs.join(", ")));
    }
    if a["origen"]["tipo"] == "agente" {
        texto.push_str(&format!("\n\nOjo: lo pide a raíz de un mensaje del agente {}, no tuyo.", a["origen"]["nombre"].as_str().unwrap_or("?")));
    }
    let guiones: Vec<&str> = a["guiones"].as_array().into_iter().flatten().filter_map(|g| g["ruta"].as_str()).collect();
    let botones = if crate::peticiones::con_guion(a) && peligros.is_empty() {
        texto.push_str(&format!("\n\nEjecuta {}: revisa su contenido y apruébalo en la web de Crewdeck.", guiones.join(", ")));
        json!([[{ "text": "Rechazar", "callback_data": format!("re:{id}") }]])
    } else if peligros.is_empty() {
        json!([[{ "text": "Aprobar", "callback_data": format!("ap:{id}") }, { "text": "Rechazar", "callback_data": format!("re:{id}") }]])
    } else {
        texto.push_str(&format!("\n\nPELIGROSO: {}. Apruébalo en la web de Crewdeck (hay que escribir el nombre del equipo).", peligros.join(", ")));
        json!([[{ "text": "Rechazar", "callback_data": format!("re:{id}") }]])
    };
    let e2 = e.clone();
    tokio::spawn(async move {
        for (_, chat) in chats {
            if let Err(m) = enviar(&e2, &t, chat, &texto, Some(botones.clone())).await {
                eprintln!("Telegram: no se pudo avisar: {m}");
            }
        }
    });
}

/// Parte un comando de shell en pasos (&&, ||, ;, | o salto de línea fuera de comillas y de paréntesis): (operador que
/// lo une al anterior, paso). Mismo criterio que `cmdPasos` en la web.
pub(crate) fn pasos(c: &str) -> Vec<(String, String)> {
    let ch: Vec<char> = c.chars().collect();
    let (mut v, mut cur, mut op) = (vec![], String::new(), String::new());
    let (mut q, mut esc, mut prof) = (None::<char>, false, 0u32);
    let mut i = 0;
    while i < ch.len() {
        let x = ch[i];
        i += 1;
        if esc {
            cur.push(x);
            esc = false;
            continue;
        }
        if x == '\\' && q != Some('\'') {
            cur.push(x);
            esc = true;
            continue;
        }
        if let Some(qq) = q {
            cur.push(x);
            if x == qq {
                q = None;
            }
            continue;
        }
        if matches!(x, '\'' | '"' | '`') {
            q = Some(x);
            cur.push(x);
            continue;
        }
        if x == '(' {
            prof += 1;
        } else if x == ')' && prof > 0 {
            prof -= 1;
        }
        if prof == 0 {
            let sig = ch.get(i).copied();
            let sep = match (x, sig) {
                ('&', Some('&')) => Some("&&"),
                ('|', Some('|')) => Some("||"),
                (';', _) | ('\n', _) => Some(";"),
                ('|', _) => Some("|"),
                _ => None,
            };
            if let Some(s) = sep {
                if s.len() == 2 {
                    i += 1;
                }
                if !cur.trim().is_empty() {
                    v.push((op.clone(), cur.trim().to_string()));
                }
                op = s.to_string();
                cur.clear();
                continue;
            }
        }
        cur.push(x);
    }
    if !cur.trim().is_empty() {
        v.push((op, cur.trim().to_string()));
    }
    v
}

/// El programa que ejecuta un paso, sin `sudo`, `env`, variables ni palabras del shell.
pub(crate) fn programa(t: &str) -> Option<String> {
    const ANTES: &[&str] = &["sudo", "env", "nohup", "nice", "time", "exec", "command", "doas"];
    const CLAVE: &[&str] = &["if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac", "!", "{", "}", "in"];
    let w: Vec<&str> = t.trim_start_matches(|c: char| c == '(' || c == '{' || c.is_whitespace()).split_whitespace().collect();
    let (mut i, mut tras) = (0, false);
    while i < w.len() {
        let x = w[i];
        let base = x.rsplit('/').next().unwrap_or(x);
        let asigna = x.split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !k.starts_with(|c: char| c.is_ascii_digit()));
        if asigna || ANTES.contains(&base) || CLAVE.contains(&x) {
            tras |= ANTES.contains(&base);
            i += 1;
            continue;
        }
        if tras && x.starts_with('-') {
            i += if matches!(x, "-u" | "-g" | "-n" | "-C" | "-D" | "-p" | "-T") { 2 } else { 1 };
            continue;
        }
        break;
    }
    let p = w.get(i)?.trim_start_matches(['"', '\'', '(']).trim_end_matches(['"', '\'', ')', ';']);
    let p = p.rsplit('/').next().unwrap_or(p);
    (!p.is_empty() && !CLAVE.contains(&p) && p.chars().all(|c| c.is_alphanumeric() || "_.+-".contains(c))).then(|| p.to_string())
}

// ---------- Bucle de lectura (getUpdates) ----------

pub fn al_arrancar(e: Estado) {
    let g = GENERACION.fetch_add(1, Ordering::SeqCst) + 1;
    tokio::spawn(async move { leer(e, g).await });
}

async fn leer(e: Estado, generacion: u64) {
    let mut desde: i64 = 0;
    loop {
        if GENERACION.load(Ordering::SeqCst) != generacion {
            return;
        }
        let Some(t) = token(&e) else {
            tokio::time::sleep(Duration::from_secs(15)).await;
            continue;
        };
        match llamar(&t, "getUpdates", &json!({ "offset": desde, "timeout": 50, "allowed_updates": ["message", "callback_query"] }), 65).await {
            Ok(v) => {
                for u in v.as_array().into_iter().flatten() {
                    desde = desde.max(u["update_id"].as_i64().unwrap_or(0) + 1);
                    if GENERACION.load(Ordering::SeqCst) != generacion {
                        return;
                    }
                    atender(&e, &t, u).await;
                }
            }
            Err(m) => {
                eprintln!("Telegram: {m}");
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        }
    }
}

/// El idioma de la persona vinculada a ese chat; si no hay, el del servidor.
fn idioma_chat(e: &Estado, chat: i64) -> String {
    let u: Option<i64> = e.0.datos.c().query_row("SELECT usuario FROM telegram_chats WHERE chat=?1", [chat], |r| r.get(0)).ok();
    u.map(|u| crate::idiomas::de_usuario(e, u)).unwrap_or_else(|| crate::idiomas::del_servidor(e))
}

fn usuario_de_chat(e: &Estado, chat: i64) -> Option<(i64, String, String, Option<String>)> {
    e.0.datos
        .c()
        .query_row("SELECT u.id, u.usuario, u.rol, COALESCE((SELECT hash FROM pines WHERE usuario=u.id), t.pin) FROM telegram_chats t JOIN usuarios u ON u.id=t.usuario WHERE t.chat=?1", [chat], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .ok()
}

fn vincular_chat(e: &Estado, usuario: i64, chat: i64, nombre: &str) {
    let c = e.0.datos.c();
    let _ = c.execute("DELETE FROM telegram_chats WHERE chat=?1 AND usuario<>?2", params![chat, usuario]);
    let _ = c.execute(
        "INSERT INTO telegram_chats (usuario,chat,nombre,vinculado) VALUES (?1,?2,?3,?4) ON CONFLICT(usuario) DO UPDATE SET chat=excluded.chat, nombre=excluded.nombre, vinculado=excluded.vinculado",
        params![usuario, chat, nombre, crate::datos::ahora()],
    );
}

/// El ID de Telegram que autorizó ese administrador.
fn id_autorizado(e: &Estado, usuario: i64) -> Option<i64> {
    e.0.datos.c().query_row("SELECT id FROM telegram_ids WHERE usuario=?1", [usuario], |r| r.get(0)).ok()
}

fn usuario_de_id(e: &Estado, id: i64) -> Option<i64> {
    e.0.datos.c().query_row("SELECT t.usuario FROM telegram_ids t JOIN usuarios u ON u.id=t.usuario WHERE t.id=?1 AND u.rol='administrador'", [id], |r| r.get(0)).ok()
}

const VINCULADO: &str = "Listo: este chat queda vinculado a Crewdeck. Te avisaré de las aprobaciones pendientes. Para aprobar desde aquí, pon un PIN en Ajustes > Telegram.";
/// Códigos equivocados (de cualquier chat) antes de anular los pendientes: son 6 cifras y no se pueden ir probando.
const MAX_FALLOS_CODIGO: u64 = 10;
static FALLOS_CODIGO: AtomicU64 = AtomicU64::new(0);

async fn atender(e: &Estado, t: &str, u: &Value) {
    if let Some(q) = u.get("callback_query") {
        return boton(e, t, q).await;
    }
    let m = &u["message"];
    let (Some(chat), Some(texto)) = (m["chat"]["id"].as_i64(), m["text"].as_str()) else { return };
    if m["chat"]["type"] != "private" {
        return;
    }
    let texto = texto.trim();
    // ¿Es el PIN que se pidió para aprobar?
    let espera = con(&ESPERA_PIN, |p| {
        p.retain(|_, (_, hasta, _)| *hasta > Instant::now());
        p.get(&chat).copied()
    });
    if let Some((aprobacion, _, intentos)) = espera {
        if !texto.starts_with('/') {
            // Que el PIN no se quede a la vista en el chat.
            let _ = llamar(t, "deleteMessage", &json!({ "chat_id": chat, "message_id": m["message_id"] }), 15).await;
            let Some((uid, usuario, rol, Some(hash))) = usuario_de_chat(e, chat) else { return };
            if rol != "administrador" {
                return;
            }
            // El mismo contador por cuenta que el PIN de Crewdeck Chat: pulsar «Aprobar» otra vez no da intentos nuevos.
            if crate::api::cuenta_bloqueada(e, "pin", uid) {
                con(&ESPERA_PIN, |p| p.remove(&chat));
                let _ = enviar(e, t, chat, "Demasiados PIN incorrectos: espera 15 minutos o apruébalo en la web.", None).await;
                return;
            }
            if !crate::api::verificar(texto, &hash) {
                crate::api::anotar_fallo_cuenta(e, "pin", uid);
                if intentos >= 2 {
                    con(&ESPERA_PIN, |p| p.remove(&chat));
                    let _ = enviar(e, t, chat, "PIN incorrecto tres veces: no se aprobó. Puedes hacerlo en la web.", None).await;
                } else {
                    con(&ESPERA_PIN, |p| p.insert(chat, (aprobacion, Instant::now() + CADUCA_PIN, intentos + 1)));
                    let _ = enviar(e, t, chat, "PIN incorrecto. Vuelve a escribirlo.", None).await;
                }
                return;
            }
            con(&ESPERA_PIN, |p| p.remove(&chat));
            let r = crate::peticiones::decidir(e, aprobacion, "aprobar", "", "", &format!("{usuario} (Telegram)"));
            let _ = enviar(e, t, chat, &match r {
                Ok(_) => "Aprobado. Crewdeck lo ejecuta y el agente recibe el resultado.".to_string(),
                Err(x) => format!("No se pudo aprobar: {}", x.1),
            }, None)
            .await;
            return;
        }
    }
    let quien = m["from"]["id"].as_i64().unwrap_or(0);
    let nombre = || [m["from"]["first_name"].as_str(), m["from"]["username"].as_str().map(|u| u.trim_start_matches('@'))].into_iter().flatten().collect::<Vec<_>>().join(" @");
    if usuario_de_chat(e, chat).is_none() {
        // El ID autorizado en Ajustes se vincula con solo escribirle al bot.
        if let Some(usuario) = usuario_de_id(e, quien) {
            vincular_chat(e, usuario, chat, &nombre());
            let _ = enviar(e, t, chat, VINCULADO, None).await;
            return;
        }
        // A un desconocido no se le contesta nada, salvo que haya un código pendiente y esté intentando usarlo.
        let hay_codigo = con(&CODIGOS, |c| {
            c.retain(|_, (_, hasta)| *hasta > Instant::now());
            !c.is_empty()
        });
        if !(hay_codigo && texto.starts_with("/vincular")) {
            return;
        }
    }
    let respuesta = if let Some(codigo) = texto.strip_prefix("/vincular").map(str::trim) {
        let encontrado = con(&CODIGOS, |c| {
            c.retain(|_, (_, hasta)| *hasta > Instant::now());
            c.remove(codigo)
        });
        match encontrado {
            Some((usuario, _)) if id_autorizado(e, usuario).is_some_and(|id| id != quien) => "Este Telegram no es el autorizado en Crewdeck (Ajustes > Telegram).".to_string(),
            Some((usuario, _)) => {
                vincular_chat(e, usuario, chat, &nombre());
                VINCULADO.to_string()
            }
            None => {
                if FALLOS_CODIGO.fetch_add(1, Ordering::SeqCst) + 1 >= MAX_FALLOS_CODIGO {
                    con(&CODIGOS, |c| c.clear());
                }
                "Ese código no vale o caducó. Genera otro en Crewdeck: Ajustes > Telegram.".to_string()
            }
        }
    } else if texto == "/estado" {
        match usuario_de_chat(e, chat) {
            Some(_) => {
                let c = e.0.datos.c();
                let pendientes: i64 = c.query_row("SELECT COUNT(*) FROM aprobaciones WHERE estado='pendiente'", [], |r| r.get(0)).unwrap_or(0);
                let agentes: i64 = c.query_row("SELECT COUNT(*) FROM agentes", [], |r| r.get(0)).unwrap_or(0);
                format!("Crewdeck en {}\nAgentes: {agentes}\nAprobaciones pendientes: {pendientes}", crate::sistema::nombre_equipo())
            }
            None => "Este chat no está vinculado. Genera un código en Crewdeck (Ajustes > Telegram) y mándamelo: /vincular 123456".to_string(),
        }
    } else {
        "Hola. Soy el bot de Crewdeck.\n/vincular <código>: vincula este chat (el código sale en Ajustes > Telegram)\n/estado: resumen rápido".to_string()
    };
    let _ = enviar(e, t, chat, &respuesta, None).await;
}

async fn boton(e: &Estado, t: &str, q: &Value) {
    let qid = q["id"].as_str().unwrap_or("").to_string();
    let chat = q["message"]["chat"]["id"].as_i64().unwrap_or(0);
    let idioma = idioma_chat(e, chat);
    let contestar = |texto: String| {
        let t = t.to_string();
        let qid = qid.clone();
        let texto = crate::idiomas::traducir(&idioma, &texto);
        async move {
            let _ = llamar(&t, "answerCallbackQuery", &json!({ "callback_query_id": qid, "text": texto }), 15).await;
        }
    };
    let Some((_, usuario, rol, pin)) = usuario_de_chat(e, chat) else {
        return contestar("Este chat no está vinculado a Crewdeck".into()).await;
    };
    if rol != "administrador" {
        return contestar("Solo un administrador puede responder".into()).await;
    }
    let datos = q["data"].as_str().unwrap_or("");
    let Some((accion, id)) = datos.split_once(':').and_then(|(a, i)| i.parse::<i64>().ok().map(|i| (a, i))) else { return };
    let Some(a) = crate::peticiones::ver(e, id) else { return contestar("Esa petición ya no existe".into()).await };
    if a["estado"] != "pendiente" {
        return contestar(format!("Ya está {}", a["estado"].as_str().unwrap_or("resuelta"))).await;
    }
    match accion {
        "re" => {
            let r = crate::peticiones::decidir(e, id, "rechazar", "Rechazado desde Telegram", "", &format!("{usuario} (Telegram)"));
            contestar(if r.is_ok() { "Rechazado".into() } else { "No se pudo rechazar".into() }).await;
            let _ = enviar(e, t, chat, &format!("Rechazaste la petición de {}.", a["agente"]["nombre"].as_str().unwrap_or("?")), None).await;
        }
        "ap" if crate::peticiones::es_peligrosa(&a) => contestar("Es peligroso: apruébalo en la web".into()).await,
        "ap" if crate::peticiones::con_guion(&a) => contestar("Ejecuta un script: revísalo y apruébalo en la web".into()).await,
        "ap" if pin.is_none() => contestar("Pon un PIN en Ajustes > Telegram para aprobar desde aquí".into()).await,
        "ap" => {
            con(&ESPERA_PIN, |p| p.insert(chat, (id, Instant::now() + CADUCA_PIN, 0)));
            contestar("Escribe tu PIN".into()).await;
            let _ = enviar(e, t, chat, "Para aprobar, escribe tu PIN de Crewdeck (tienes 2 minutos). Borraré el mensaje.", None).await;
        }
        _ => {}
    }
}

// ---------- API (administradores) ----------

pub async fn estado(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let bot = match token(&e) {
        Some(t) => llamar(&t, "getMe", &json!({}), 15).await.ok().map(|b| json!({ "usuario": b["username"], "nombre": b["first_name"] })),
        None => None,
    };
    let c = e.0.datos.c();
    let mut q = c.prepare("SELECT t.usuario, u.usuario, t.nombre, t.pin IS NOT NULL, t.vinculado, t.chat FROM telegram_chats t JOIN usuarios u ON u.id=t.usuario ORDER BY t.vinculado").map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer"))?;
    let v: Vec<Value> = q
        .query_map([], |r| Ok(json!({ "usuario_id": r.get::<_, i64>(0)?, "usuario": r.get::<_, String>(1)?, "telegram": r.get::<_, Option<String>>(2)?, "pin": r.get::<_, bool>(3)?, "vinculado": r.get::<_, i64>(4)?, "id": r.get::<_, i64>(5)? })))
        .map(|f| f.filter_map(Result::ok).collect())
        .unwrap_or_default();
    let yo_v = v.iter().find(|x| x["usuario_id"] == yo.id).cloned();
    let mi_id: Option<i64> = c.query_row("SELECT id FROM telegram_ids WHERE usuario=?1", [yo.id], |r| r.get(0)).ok();
    Ok(Json(json!({ "configurado": token(&e).is_some(), "bot": bot, "vinculados": v, "yo": yo_v, "mi_id": mi_id })))
}

#[derive(Deserialize)]
pub struct Token {
    token: String,
    mi_contrasena: String,
}

pub async fn poner_token(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Token>) -> R<Json<Value>> {
    use std::os::unix::fs::PermissionsExt;
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let t = p.token.trim();
    if !token_valido(t) {
        return Err(error(StatusCode::BAD_REQUEST, "Ese no parece un token de bot (se ve así: 123456789:ABC…; te lo da @BotFather)"));
    }
    let b = llamar(t, "getMe", &json!({}), 20).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    let f = archivo_token(&e);
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d).map_err(|x| error(StatusCode::INTERNAL_SERVER_ERROR, &x.to_string()))?;
    }
    let tmp = f.with_extension("nuevo");
    std::fs::write(&tmp, t).map_err(|x| error(StatusCode::INTERNAL_SERVER_ERROR, &x.to_string()))?;
    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    std::fs::rename(&tmp, &f).map_err(|x| error(StatusCode::INTERNAL_SERVER_ERROR, &x.to_string()))?;
    // Otro bot = otros chats: los vínculos de antes ya no sirven.
    let _ = e.0.datos.c().execute("DELETE FROM telegram_chats", []);
    al_arrancar(e.clone());
    Ok(Json(json!({ "bot": { "usuario": b["username"], "nombre": b["first_name"] } })))
}

#[derive(Deserialize)]
pub struct SoloContrasena {
    mi_contrasena: String,
}

pub async fn quitar_token(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<SoloContrasena>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let _ = std::fs::remove_file(archivo_token(&e));
    let _ = e.0.datos.c().execute_batch("DELETE FROM telegram_chats; DELETE FROM telegram_ids;");
    GENERACION.fetch_add(1, Ordering::SeqCst);
    Ok(Json(json!({ "configurado": false })))
}

/// Código de un solo uso (10 min) para vincular el chat: se le manda al bot `/vincular <código>`.
pub async fn codigo(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    use rand::Rng;
    let yo = admin(&e, &h)?;
    if token(&e).is_none() {
        return Err(error(StatusCode::CONFLICT, "Primero pon el token del bot"));
    }
    let c = format!("{:06}", rand::thread_rng().gen_range(0..1_000_000));
    FALLOS_CODIGO.store(0, Ordering::SeqCst);
    con(&CODIGOS, |m| {
        m.retain(|_, (u, hasta)| *hasta > Instant::now() && *u != yo.id);
        m.insert(c.clone(), (yo.id, Instant::now() + CADUCA_CODIGO));
    });
    Ok(Json(json!({ "codigo": c, "caduca_en": CADUCA_CODIGO.as_secs(), "orden": format!("/vincular {c}") })))
}

#[derive(Deserialize)]
pub struct Pin {
    pin: String,
    mi_contrasena: String,
}

pub async fn poner_pin(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Pin>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let pin = p.pin.trim();
    if !(4..=8).contains(&pin.len()) || !pin.chars().all(|c| c.is_ascii_digit()) {
        return Err(error(StatusCode::BAD_REQUEST, "El PIN son de 4 a 8 números"));
    }
    let n = e.0.datos.c().execute("UPDATE telegram_chats SET pin=?1 WHERE usuario=?2", params![crate::api::hashear(pin)?, yo.id]).unwrap_or(0);
    if n == 0 {
        return Err(error(StatusCode::CONFLICT, "Primero vincula tu chat de Telegram"));
    }
    // Un solo PIN de aprobaciones por persona (Telegram y Crewdeck Chat).
    let _ = e.0.datos.c().execute("INSERT INTO pines (usuario,hash) SELECT usuario,pin FROM telegram_chats WHERE usuario=?1 AND pin IS NOT NULL LIMIT 1 ON CONFLICT(usuario) DO UPDATE SET hash=excluded.hash", [yo.id]);
    Ok(Json(json!({ "pin": true })))
}

#[derive(Deserialize)]
pub struct MiId {
    /// Vacío = quitarlo.
    id: String,
    mi_contrasena: String,
}

fn leer_id(t: &str) -> Option<i64> {
    let t = t.trim();
    if !(5..=15).contains(&t.len()) || !t.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    t.parse().ok()
}

/// Autoriza el ID de Telegram de quien llama: solo esa cuenta de Telegram puede vincularse a su usuario de Crewdeck.
pub async fn poner_id(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<MiId>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    if p.id.trim().is_empty() {
        let _ = e.0.datos.c().execute("DELETE FROM telegram_ids WHERE usuario=?1", [yo.id]);
        return Ok(Json(json!({ "mi_id": null, "vinculado": usuario_vinculado(&e, yo.id) })));
    }
    let id = leer_id(&p.id).ok_or_else(|| error(StatusCode::BAD_REQUEST, "El ID de Telegram es un número (por ejemplo 123456789), no tu @usuario ni tu teléfono"))?;
    {
        let c = e.0.datos.c();
        let de_otro: bool = c
            .query_row("SELECT EXISTS(SELECT 1 FROM telegram_ids WHERE id=?1 AND usuario<>?2) OR EXISTS(SELECT 1 FROM telegram_chats WHERE chat=?1 AND usuario<>?2)", params![id, yo.id], |r| r.get(0))
            .unwrap_or(true);
        if de_otro {
            return Err(error(StatusCode::CONFLICT, "Ese ID ya lo usa otro administrador"));
        }
        c.execute("INSERT INTO telegram_ids (usuario,id) VALUES (?1,?2) ON CONFLICT(usuario) DO UPDATE SET id=excluded.id", params![yo.id, id])
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar el ID"))?;
        // Un chat vinculado que no sea el autorizado deja de valer (en un chat privado, el ID del chat es el de la persona).
        let _ = c.execute("DELETE FROM telegram_chats WHERE usuario=?1 AND chat<>?2", params![yo.id, id]);
    }
    crate::bitacora::anotar(&e, "sistema", &format!("{} autorizó su ID de Telegram", yo.usuario), json!({ "ruta": "ajustes" }));
    // Si ya le había escrito al bot, Telegram deja mandarle un mensaje y queda vinculado ahora mismo.
    let mut vinculado = usuario_vinculado(&e, yo.id);
    if let (false, Some(t)) = (vinculado, token(&e)) {
        if let Ok(m) = llamar(&t, "sendMessage", &json!({ "chat_id": id, "text": VINCULADO }), 15).await {
            let n = [m["chat"]["first_name"].as_str(), m["chat"]["username"].as_str()].into_iter().flatten().collect::<Vec<_>>().join(" @");
            vincular_chat(&e, yo.id, id, &n);
            vinculado = true;
        }
    }
    Ok(Json(json!({ "mi_id": id, "vinculado": vinculado })))
}

fn usuario_vinculado(e: &Estado, usuario: i64) -> bool {
    e.0.datos.c().query_row("SELECT 1 FROM telegram_chats WHERE usuario=?1", [usuario], |_| Ok(())).is_ok()
}

fn quitar_vinculo(e: &Estado, usuario: i64) {
    let c = e.0.datos.c();
    let _ = c.execute("DELETE FROM telegram_chats WHERE usuario=?1", [usuario]);
    // También el ID: si no, volvería a vincularse con el siguiente mensaje.
    let _ = c.execute("DELETE FROM telegram_ids WHERE usuario=?1", [usuario]);
}

/// Desvincula el chat de quien llama.
pub async fn desvincular(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    quitar_vinculo(&e, yo.id);
    Ok(Json(json!({ "vinculado": false })))
}

/// Desvincula el Telegram de otro administrador.
pub async fn desvincular_otro(State(e): State<Estado>, h: HeaderMap, axum::extract::Path(usuario): axum::extract::Path<i64>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    quitar_vinculo(&e, usuario);
    crate::bitacora::anotar(&e, "sistema", &format!("{} desvinculó el Telegram de otro administrador", yo.usuario), json!({ "ruta": "ajustes" }));
    Ok(Json(json!({ "vinculado": false })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn comandos_en_pasos() {
        let v = |c: &str| pasos(c).into_iter().map(|(o, t)| format!("{o}|{t}")).collect::<Vec<_>>();
        assert_eq!(v("apt update && apt install -y jq"), ["|apt update", "&&|apt install -y jq"]);
        assert_eq!(v(r#"docker ps --format "{{.Names}} | x" | grep web; echo fin"#), [r#"|docker ps --format "{{.Names}} | x""#, "||grep web", ";|echo fin"]);
        assert_eq!(v("echo $(date; uptime) >> /tmp/x"), ["|echo $(date; uptime) >> /tmp/x"]);
        assert_eq!(v("ls 2>&1 | head -3 || true"), ["|ls 2>&1", "||head -3", "|||true"]);
        assert_eq!(v("uptime"), ["|uptime"]);
        let p = |t: &str| programa(t);
        assert_eq!(p("sudo -u www-data php artisan migrate").as_deref(), Some("php"));
        assert_eq!(p(r#"FOO=1 /usr/bin/env python3 -c "x""#).as_deref(), Some("python3"));
        assert_eq!(p("nice -n 10 /usr/local/bin/restic backup").as_deref(), Some("restic"));
        assert_eq!(p("if true").as_deref(), Some("true"));
        assert_eq!(p("then").as_deref(), None);
    }

    #[test]
    fn ids_de_telegram() {
        assert_eq!(leer_id(" 123456789 "), Some(123456789));
        for malo in ["", "@lucas", "-100123456", "12", "+526621234567", "1234567890123456"] {
            assert!(leer_id(malo).is_none(), "{malo}");
        }
    }

    #[test]
    fn tokens_y_citas() {
        assert!(token_valido("123456789:AAFh3kZx_abcdefghijklmnopqrstuvwxyz12"));
        assert!(!token_valido("hola") && !token_valido("12:abc") && !token_valido("123456789:AAF h3kZxabcdefghijklmnopqrstuvwxyz12"));
        assert_eq!(citar(r#"a"b\c"#), r#""a\"b\\c""#);
        assert_eq!(citar("x\ny"), "\"x\\ny\"");
    }
}
