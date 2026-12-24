//! Máquinas virtuales, V3 (Plan de la fase 6): la pantalla de una máquina en el navegador con noVNC.
//!
//! VNC no abre ningún puerto, ni siquiera en 127.0.0.1 (los agentes corren en este equipo): libvirt lo deja en un
//! socket Unix que solo abre root. El núcleo pide al ayudante `vm_pantalla` y, tras su «ok», esa misma conexión lleva
//! el VNC en crudo; aquí se empalma con un WebSocket binario. El `Origin` lo comprueba `intermediario::mismo_origen`.

use crate::api::{admin, error, Estado, R};
use crate::vms::uuid_valido;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

const VIDA_PASE: i64 = 60;
pub(crate) const MAX_PANTALLAS: usize = 4;
/// pase → (usuario, máquina, caduca)
static PASES: Mutex<Option<HashMap<String, (i64, String, i64)>>> = Mutex::new(None);
static ABIERTAS: AtomicUsize = AtomicUsize::new(0);

fn usar_pase(pase: &str, usuario: i64, vm: &str) -> bool {
    let ahora = crate::datos::ahora();
    let mut g = PASES.lock().unwrap_or_else(|x| x.into_inner());
    let Some(m) = g.as_mut() else { return false };
    matches!(m.remove(pase), Some((u, v, hasta)) if u == usuario && v == vm && hasta > ahora)
}

/// `POST /api/vms/{id}/pantalla/pase` → `{pase}` de un solo uso, 60 s. No pide otra vez el segundo factor: la VM ya
/// pide su propia sesión.
pub async fn pase(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    if !uuid_valido(&id) {
        return Err(error(StatusCode::NOT_FOUND, "Esa máquina no existe"));
    }
    if ABIERTAS.load(Ordering::Relaxed) >= MAX_PANTALLAS {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Ya hay demasiadas pantallas abiertas: cierra alguna"));
    }
    let mut b = [0u8; 24];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut b);
    let pase = hex::encode(b);
    let ahora = crate::datos::ahora();
    let mut g = PASES.lock().unwrap_or_else(|x| x.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    m.retain(|_, x| x.2 > ahora);
    m.insert(pase.clone(), (u.id, id, ahora + VIDA_PASE));
    Ok(Json(json!({ "pase": pase, "caduca_seg": VIDA_PASE })))
}

#[derive(Deserialize)]
pub struct Abrir {
    pase: String,
}

/// Lee la respuesta del ayudante byte a byte hasta el salto de línea: lo que venga después ya es VNC.
async fn respuesta(s: &mut tokio::net::UnixStream) -> Result<(), String> {
    use tokio::io::AsyncReadExt;
    let mut linea = Vec::new();
    let mut b = [0u8; 1];
    while linea.len() < 4096 {
        if s.read(&mut b).await.map_err(|x| x.to_string())? == 0 {
            return Err("El ayudante cerró la conexión".into());
        }
        if b[0] == b'\n' {
            break;
        }
        linea.push(b[0]);
    }
    let v: Value = serde_json::from_slice(&linea).map_err(|_| "Respuesta del ayudante no válida".to_string())?;
    match v["error"].as_str() {
        Some(m) => Err(m.to_string()),
        None => Ok(()),
    }
}

/// `GET /api/vms/{id}/pantalla?pase=` → WebSocket binario con el VNC de la máquina.
pub async fn abrir(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>, Query(q): Query<Abrir>, ws: WebSocketUpgrade) -> R<Response> {
    use tokio::io::AsyncWriteExt;
    let u = admin(&e, &h)?;
    if !uuid_valido(&id) || !usar_pase(&q.pase, u.id, &id) {
        return Err(error(StatusCode::FORBIDDEN, "El pase no es válido o caducó: vuelve a abrir la pantalla"));
    }
    if ABIERTAS.load(Ordering::Relaxed) >= MAX_PANTALLAS {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Ya hay demasiadas pantallas abiertas: cierra alguna"));
    }
    let mut s = tokio::net::UnixStream::connect(crate::ayudante::SOCKET).await.map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "El ayudante del sistema no está en marcha"))?;
    let pedido = format!("{}\n", json!({ "accion": "vm_pantalla", "args": { "id": id } }));
    s.write_all(pedido.as_bytes()).await.map_err(|x| error(StatusCode::BAD_GATEWAY, &x.to_string()))?;
    match tokio::time::timeout(std::time::Duration::from_secs(20), respuesta(&mut s)).await {
        Ok(Ok(())) => {}
        Ok(Err(m)) => return Err(error(crate::vms::codigo(&m), &m)),
        Err(_) => return Err(error(StatusCode::GATEWAY_TIMEOUT, "El ayudante tardó demasiado en responder")),
    }
    crate::bitacora::anotar(&e, "sistema", &format!("{} abrió la pantalla de la máquina virtual {id}", u.usuario), json!({ "ruta": "vms" }));
    Ok(ws.protocols(["binary"]).on_upgrade(move |w| async move {
        ABIERTAS.fetch_add(1, Ordering::Relaxed);
        empalmar(w, s).await;
        ABIERTAS.fetch_sub(1, Ordering::Relaxed);
    }))
}

async fn empalmar(mut w: WebSocket, s: tokio::net::UnixStream) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut lee, mut escribe) = s.into_split();
    let mut b = vec![0u8; 64 * 1024];
    loop {
        tokio::select! {
            r = lee.read(&mut b) => match r {
                Ok(0) | Err(_) => break,
                Ok(n) => { if w.send(Message::Binary(b[..n].to_vec().into())).await.is_err() { break; } }
            },
            m = w.recv() => {
                let datos = match m {
                    Some(Ok(Message::Binary(d))) => d.to_vec(),
                    Some(Ok(Message::Text(t))) => t.as_bytes().to_vec(),
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => continue,
                };
                if escribe.write_all(&datos).await.is_err() { break; }
            }
        }
    }
    let _ = escribe.shutdown().await;
    let _ = w.send(Message::Close(None)).await;
}
