//! Terminal en el navegador (DISENO §5.23). Por ahora: dentro de un contenedor (fase 2, S2).
//! Para abrirla se vuelve a pedir el segundo factor (o la contraseña si no lo tiene): eso da un **pase** de un solo
//! uso que caduca en 60 s. Con el pase se abre un WebSocket; Crewdeck crea una pseudo-terminal (PTY) y conecta en ella
//! `docker exec -it`. Nada de credenciales pasa por el navegador.

use crate::api::{admin, error, Estado, R};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

const VIDA_PASE: i64 = 60;
pub(crate) const MAX_TERMINALES: usize = 4;
static PASES: Mutex<Option<HashMap<String, (i64, i64)>>> = Mutex::new(None);
pub(crate) static ABIERTAS: AtomicUsize = AtomicUsize::new(0);

#[derive(Deserialize)]
pub struct PedidoPase {
    #[serde(default)]
    codigo: String,
    #[serde(default)]
    contrasena: String,
}

/// Vuelve a pedir el segundo factor (o la contraseña) y da un pase de un solo uso.
pub async fn pase(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<PedidoPase>) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    let ip = dir.ip();
    if crate::api::bloqueado(&e, ip) {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Demasiados intentos. Espera 15 minutos."));
    }
    if u.totp_activo {
        let paso = e.0.datos.totp(u.id).and_then(|(sec, _, ultimo)| crate::totp::verificar(sec.as_deref()?, p.codigo.trim(), ultimo));
        let Some(paso) = paso else {
            crate::api::anotar_fallo(&e, ip);
            return Err(crate::api::Error(StatusCode::FORBIDDEN, "El código no es válido o ya se usó. Espera al siguiente.".into(), Some(json!({ "pide": "codigo" }))));
        };
        let _ = e.0.datos.totp_usado(u.id, paso);
    } else {
        let ok = e.0.datos.hash_por_id(u.id).map(|hh| crate::api::verificar(&p.contrasena, &hh)).unwrap_or(false);
        if !ok {
            crate::api::anotar_fallo(&e, ip);
            return Err(crate::api::Error(StatusCode::FORBIDDEN, "La contraseña no es correcta".into(), Some(json!({ "pide": "contrasena" }))));
        }
    }
    let mut b = [0u8; 24];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut b);
    let pase = hex::encode(b);
    let ahora = crate::datos::ahora();
    let mut g = PASES.lock().unwrap_or_else(|x| x.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    m.retain(|_, (_, hasta)| *hasta > ahora);
    m.insert(pase.clone(), (u.id, ahora + VIDA_PASE));
    Ok(Json(json!({ "pase": pase, "caduca_seg": VIDA_PASE })))
}

/// Qué pide `pase` a esta persona, para que la interfaz muestre el campo correcto.
pub async fn que_pide(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    Ok(Json(json!({ "pide": if u.totp_activo { "codigo" } else { "contrasena" }, "abiertas": ABIERTAS.load(Ordering::Relaxed), "max": MAX_TERMINALES })))
}

pub(crate) fn usar_pase(pase: &str, usuario: i64) -> bool {
    let ahora = crate::datos::ahora();
    let mut g = PASES.lock().unwrap_or_else(|x| x.into_inner());
    let Some(m) = g.as_mut() else { return false };
    matches!(m.remove(pase), Some((u, hasta)) if u == usuario && hasta > ahora)
}

#[derive(Deserialize)]
pub struct Abrir {
    pub(crate) pase: String,
    #[serde(default)]
    pub(crate) cols: Option<u16>,
    #[serde(default)]
    pub(crate) filas: Option<u16>,
}

/// WebSocket de la terminal de un contenedor. Entra: binario o texto = teclas; texto JSON `{"tam":[cols,filas]}` = cambiar tamaño.
/// Sale: binario con lo que escribe la terminal; texto JSON `{"fin": código}` al cerrarse.
pub async fn contenedor(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>, Query(q): Query<Abrir>, ws: WebSocketUpgrade) -> R<Response> {
    let u = admin(&e, &h)?;
    if !usar_pase(&q.pase, u.id) {
        return Err(error(StatusCode::FORBIDDEN, "El pase no es válido o caducó: vuelve a confirmar"));
    }
    let completo = crate::docker::contenedor_para_terminal(&id).await?;
    if ABIERTAS.load(Ordering::Relaxed) >= MAX_TERMINALES {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Ya hay demasiadas terminales abiertas: cierra alguna"));
    }
    eprintln!("{} abre una terminal en el contenedor {}", u.usuario, &completo[..completo.len().min(12)]);
    let (cols, filas) = (q.cols.unwrap_or(100).clamp(10, 500), q.filas.unwrap_or(30).clamp(5, 200));
    Ok(ws.on_upgrade(move |s| async move {
        ABIERTAS.fetch_add(1, Ordering::Relaxed);
        let prog = ["docker", "exec", "-it", "-e", "TERM=xterm-256color", &completo, "sh", "-c", "if command -v bash >/dev/null 2>&1; then exec bash -l; else exec sh -l; fi"].map(String::from).to_vec();
        if let Err(m) = sesion(s, prog, vec![], cols, filas).await {
            eprintln!("Terminal: {m}");
        }
        ABIERTAS.fetch_sub(1, Ordering::Relaxed);
    }))
}

/// `GET /api/agentes/{id}/terminal`: el «modo terminal» del chat, el CLI del agente en su contenedor (con pase, como Docker).
pub async fn agente(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Query(q): Query<Abrir>, ws: WebSocketUpgrade) -> R<Response> {
    let u = admin(&e, &h)?;
    if !usar_pase(&q.pase, u.id) {
        return Err(error(StatusCode::FORBIDDEN, "El pase no es válido o caducó: vuelve a confirmar"));
    }
    let f = e.0.datos.agente(id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese agente no existe"))?;
    let el = crate::api::eleccion_de(&e, id);
    let ctx = crate::motores::contexto_tokens(crate::motores::contexto_o_normal(&f.tipo, el["contexto"].as_str().unwrap_or("")));
    let orden = crate::motores::guion_terminal(&f.tipo, el["modelo"].as_str().unwrap_or(""), el["esfuerzo"].as_str().unwrap_or(""), el["agente"].as_str().unwrap_or(""), ctx)
        .ok_or_else(|| error(StatusCode::BAD_REQUEST, "Este agente no tiene modo terminal"))?;
    if ABIERTAS.load(Ordering::Relaxed) >= MAX_TERMINALES {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Ya hay demasiadas terminales abiertas: cierra alguna"));
    }
    eprintln!("{} abre el modo terminal del agente {id}", u.usuario);
    let (cols, filas) = (q.cols.unwrap_or(100).clamp(10, 500), q.filas.unwrap_or(30).clamp(5, 200));
    let c = crate::agentes::contenedor(id);
    Ok(ws.on_upgrade(move |s| async move {
        ABIERTAS.fetch_add(1, Ordering::Relaxed);
        let prog = ["docker", "exec", "-it", "-e", "TERM=xterm-256color", "-w", "/home/agente/trabajo", &c, "sh", "-c", &orden].map(String::from).to_vec();
        if let Err(m) = sesion(s, prog, vec![], cols, filas).await {
            eprintln!("Terminal: {m}");
        }
        ABIERTAS.fetch_sub(1, Ordering::Relaxed);
    }))
}

// ---------- PTY sin dependencias extra (glibc) ----------

#[repr(C)]
struct Winsize {
    filas: u16,
    cols: u16,
    x: u16,
    y: u16,
}

extern "C" {
    fn openpty(amo: *mut i32, esclavo: *mut i32, nombre: *mut i8, termp: *const core::ffi::c_void, winp: *const Winsize) -> i32;
    fn ioctl(fd: i32, req: u64, ...) -> i32;
    fn setsid() -> i32;
}
const TIOCSWINSZ: u64 = 0x5414;
const TIOCSCTTY: u64 = 0x540E;

fn abrir_pty(cols: u16, filas: u16) -> std::io::Result<(OwnedFd, OwnedFd)> {
    let (mut a, mut b) = (-1, -1);
    let w = Winsize { filas, cols, x: 0, y: 0 };
    if unsafe { openpty(&mut a, &mut b, std::ptr::null_mut(), std::ptr::null(), &w) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { (OwnedFd::from_raw_fd(a), OwnedFd::from_raw_fd(b)) })
}

fn cambiar_tam(fd: i32, cols: u16, filas: u16) {
    let w = Winsize { filas, cols, x: 0, y: 0 };
    unsafe {
        ioctl(fd, TIOCSWINSZ, &w as *const Winsize);
    }
}

/// Lanza un programa con una PTY como terminal de control. Devuelve el proceso y el lado amo.
pub(crate) fn lanzar(prog: &[String], entorno: Vec<(String, String)>, cols: u16, filas: u16) -> Result<(std::process::Child, OwnedFd), String> {
    use std::os::unix::process::CommandExt;
    let (amo, esclavo) = abrir_pty(cols, filas).map_err(|e| e.to_string())?;
    let fd_esclavo = esclavo.as_raw_fd();
    let mut cmd = std::process::Command::new(&prog[0]);
    cmd.args(&prog[1..]).envs(entorno).env("TERM", "xterm-256color")
        .stdin(esclavo.try_clone().map_err(|e| e.to_string())?)
        .stdout(esclavo.try_clone().map_err(|e| e.to_string())?)
        .stderr(esclavo.try_clone().map_err(|e| e.to_string())?);
    unsafe {
        cmd.pre_exec(move || {
            // Sesión nueva con la PTY como terminal de control: así Ctrl+C y el tamaño llegan bien.
            setsid();
            ioctl(fd_esclavo, TIOCSCTTY, 0);
            Ok(())
        });
    }
    let hijo = cmd.spawn().map_err(|e| format!("no se pudo lanzar {}: {e}", prog[0]))?;
    // Al volver se cierran todas las copias del lado esclavo (cmd y esclavo): si no, la lectura nunca ve el final cuando el programa sale.
    Ok((hijo, amo))
}

/// Abre la terminal de un programa (`docker exec -it …` o `ssh -tt …`) dentro de una PTY y la conecta al WebSocket.
pub(crate) async fn sesion(mut s: WebSocket, prog: Vec<String>, entorno: Vec<(String, String)>, cols: u16, filas: u16) -> Result<(), String> {
    use std::io::{Read, Write};
    let (mut hijo, amo) = lanzar(&prog, entorno, cols, filas)?;
    let fd_amo = amo.as_raw_fd();
    let mut leer = std::fs::File::from(amo.try_clone().map_err(|e| e.to_string())?);
    let mut escribir = std::fs::File::from(amo);
    // Lo que sale de la PTY se lee en un hilo (lectura bloqueante) y pasa por un canal.
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            match leer.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.blocking_send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let inactiva = std::time::Duration::from_secs(30 * 60);
    loop {
        tokio::select! {
            sale = rx.recv() => match sale {
                Some(b) => { if s.send(Message::Binary(b.into())).await.is_err() { break; } }
                None => break,
            },
            entra = tokio::time::timeout(inactiva, s.recv()) => match entra {
                Err(_) => { let _ = s.send(Message::Text(json!({ "fin": null, "motivo": "Se cerró tras 30 minutos sin uso" }).to_string().into())).await; break; }
                Ok(None) | Ok(Some(Err(_))) | Ok(Some(Ok(Message::Close(_)))) => break,
                Ok(Some(Ok(Message::Binary(b)))) => { if escribir.write_all(&b).is_err() { break; } }
                Ok(Some(Ok(Message::Text(t)))) => {
                    match serde_json::from_str::<Value>(&t) {
                        Ok(v) if v["tam"].is_array() => {
                            let c = v["tam"][0].as_u64().unwrap_or(100).clamp(10, 500) as u16;
                            let f = v["tam"][1].as_u64().unwrap_or(30).clamp(5, 200) as u16;
                            cambiar_tam(fd_amo, c, f);
                        }
                        _ => { if escribir.write_all(t.as_bytes()).is_err() { break; } }
                    }
                }
                Ok(Some(Ok(_))) => {}
            },
        }
    }
    drop(escribir);
    let _ = hijo.kill();
    let codigo = tokio::task::spawn_blocking(move || hijo.wait().ok().and_then(|x| x.code())).await.ok().flatten();
    let _ = s.send(Message::Text(json!({ "fin": codigo }).to_string().into())).await;
    let _ = s.send(Message::Close(None)).await;
    Ok(())
}
