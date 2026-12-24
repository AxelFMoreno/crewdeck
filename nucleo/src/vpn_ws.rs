//! Encargo 68b: WireGuard dentro de WebSocket, para entrar a casa sin abrir puertos (contrato en PLAN-FASE7 §68).
//! `GET /api/vpn/ws` con el token de un teléfono que tiene permiso `vpn` (57a/68b) y *upgrade* a WebSocket: cada mensaje
//! binario es un paquete de WireGuard que se manda tal cual por UDP a `127.0.0.1:<puerto de la VPN>`, y cada respuesta
//! vuelve como mensaje binario. El núcleo no descifra nada: WireGuard autentica cada paquete; el token solo decide quién
//! llega al puerto. Llega por el túnel de Cloudflare o por el dominio del intermediario, igual que el panel.
//!
//! Límites: una conexión por teléfono (la nueva sustituye a la vieja), paquetes de hasta `MAX_PAQUETE` bytes, y se
//! cierra tras `INACTIVO` sin tráfico (WireGuard manda un *keepalive* cada 25 s).

use crate::api::{error, Estado, R};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch};

pub(crate) const MAX_PAQUETE: usize = 2048;
pub(crate) const INACTIVO: Duration = Duration::from_secs(180);

/// Teléfono → (número de conexión, aviso para cerrarla).
static ACTIVAS: Mutex<Option<HashMap<i64, (u64, watch::Sender<bool>)>>> = Mutex::new(None);
static SIGUIENTE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Registra la conexión nueva de un teléfono y le pide cerrar a la anterior → (número, aviso de cierre).
fn registrar(dispositivo: i64) -> (u64, watch::Receiver<bool>) {
    let n = SIGUIENTE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (tx, rx) = watch::channel(false);
    let mut g = ACTIVAS.lock().unwrap_or_else(|x| x.into_inner());
    if let Some((_, vieja)) = g.get_or_insert_with(HashMap::new).insert(dispositivo, (n, tx)) {
        let _ = vieja.send(true);
    }
    (n, rx)
}

fn soltar(dispositivo: i64, n: u64) {
    let mut g = ACTIVAS.lock().unwrap_or_else(|x| x.into_inner());
    if let Some(m) = g.as_mut() {
        // Solo si sigue siendo la nuestra (una nueva ya la habrá sustituido).
        if m.get(&dispositivo).is_some_and(|(k, _)| *k == n) {
            m.remove(&dispositivo);
        }
    }
}

/// El puente: lo que llega por `entrada` va por UDP a `destino`; lo que responde va a `salida`.
/// Termina cuando se cierra la entrada, se pide cerrar, o pasa `inactivo` sin tráfico en ningún sentido.
pub(crate) async fn puente(mut entrada: mpsc::Receiver<Vec<u8>>, salida: mpsc::Sender<Vec<u8>>, destino: SocketAddr, mut cerrar: watch::Receiver<bool>, inactivo: Duration) -> Result<(), String> {
    let udp = UdpSocket::bind("127.0.0.1:0").await.map_err(|e| e.to_string())?;
    udp.connect(destino).await.map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; MAX_PAQUETE];
    loop {
        tokio::select! {
            m = entrada.recv() => match m {
                Some(p) if !p.is_empty() && p.len() <= MAX_PAQUETE => { let _ = udp.send(&p).await; }
                Some(_) => {}
                None => return Ok(()),
            },
            r = udp.recv(&mut buf) => match r {
                Ok(n) => { if salida.send(buf[..n].to_vec()).await.is_err() { return Ok(()); } }
                // ICMP «puerto inalcanzable» si WireGuard no escucha: se sigue esperando.
                Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
            },
            _ = cerrar.changed() => return Ok(()),
            _ = tokio::time::sleep(inactivo) => return Ok(()),
        }
    }
}

/// GET /api/vpn/ws
pub async fn ws(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, up: WebSocketUpgrade) -> R<Response> {
    let (id, nombre) = crate::dispositivos::con_vpn(&e, &h, Some(dir.ip()))?;
    if !crate::vpn::activa(&e) {
        return Err(error(StatusCode::SERVICE_UNAVAILABLE, "La VPN de Crewdeck está apagada"));
    }
    let destino: SocketAddr = ([127, 0, 0, 1], crate::vpn::puerto(&e)).into();
    let (n, cerrar) = registrar(id);
    anotar_entrada(&e, &nombre);
    Ok(up.max_message_size(MAX_PAQUETE).max_frame_size(MAX_PAQUETE).on_upgrade(move |s| atender(s, id, n, destino, cerrar)))
}

/// Solo la primera vez por arranque y teléfono queda en la bitácora (se reconecta a menudo).
fn anotar_entrada(e: &Estado, nombre: &str) {
    static VISTOS: Mutex<Option<std::collections::HashSet<String>>> = Mutex::new(None);
    let nuevo = VISTOS.lock().unwrap_or_else(|x| x.into_inner()).get_or_insert_with(Default::default).insert(nombre.to_string());
    if nuevo {
        crate::bitacora::anotar(e, "sistema", &format!("El teléfono «{nombre}» entró a la VPN por el túnel (WebSocket)"), serde_json::json!({ "ruta": "red" }));
    }
}

async fn atender(mut s: WebSocket, id: i64, n: u64, destino: SocketAddr, cerrar: watch::Receiver<bool>) {
    let (a_udp, entrada) = mpsc::channel::<Vec<u8>>(256);
    let (salida, mut de_udp) = mpsc::channel::<Vec<u8>>(256);
    let t = tokio::spawn(puente(entrada, salida, destino, cerrar, INACTIVO));
    loop {
        tokio::select! {
            m = s.recv() => match m {
                Some(Ok(Message::Binary(b))) => { if a_udp.send(b.to_vec()).await.is_err() { break; } }
                Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) | Some(Ok(Message::Text(_))) => {}
                _ => break,
            },
            p = de_udp.recv() => match p {
                Some(p) => { if s.send(Message::Binary(p.into())).await.is_err() { break; } }
                None => break,
            },
        }
    }
    drop(a_udp);
    t.abort();
    let _ = s.send(Message::Close(None)).await;
    soltar(id, n);
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[tokio::test]
    async fn puente_con_udp_de_verdad() {
        // Un «WireGuard» de eco en un puerto local.
        let eco = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let destino = eco.local_addr().unwrap();
        tokio::spawn(async move {
            let mut b = [0u8; 4096];
            loop {
                let Ok((n, de)) = eco.recv_from(&mut b).await else { break };
                let mut r = b"eco:".to_vec();
                r.extend_from_slice(&b[..n]);
                let _ = eco.send_to(&r, de).await;
            }
        });
        let (tx, entrada) = mpsc::channel(8);
        let (salida, mut rx) = mpsc::channel(8);
        let (cierra, cerrar) = watch::channel(false);
        let t = tokio::spawn(puente(entrada, salida, destino, cerrar, Duration::from_secs(5)));
        tx.send(b"hola".to_vec()).await.unwrap();
        assert_eq!(tokio::time::timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap(), b"eco:hola");
        // Vacíos y demasiado grandes no se mandan.
        tx.send(vec![]).await.unwrap();
        tx.send(vec![1u8; MAX_PAQUETE + 1]).await.unwrap();
        tx.send(b"otro".to_vec()).await.unwrap();
        assert_eq!(tokio::time::timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap(), b"eco:otro");
        // Pedir cerrar termina el puente.
        cierra.send(true).unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(2), t).await.unwrap().unwrap().is_ok());
    }

    #[tokio::test]
    async fn se_cierra_sin_trafico_y_sin_wireguard() {
        // Nadie escucha en el destino: el puente no se cae por el ICMP y se cierra al pasar el tiempo sin tráfico.
        let libre = UdpSocket::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
        let (tx, entrada) = mpsc::channel(8);
        let (salida, _rx) = mpsc::channel(8);
        let (_cierra, cerrar) = watch::channel(false);
        let t = tokio::spawn(puente(entrada, salida, libre, cerrar, Duration::from_millis(400)));
        tx.send(b"nadie".to_vec()).await.unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(3), t).await.unwrap().unwrap().is_ok());
    }

    #[test]
    fn una_conexion_por_telefono() {
        let (na, a) = registrar(991);
        assert!(!*a.borrow());
        let (nb, _b) = registrar(991);
        assert!(*a.borrow(), "la vieja recibe la orden de cerrar");
        soltar(991, na); // la vieja no quita a la nueva
        assert!(ACTIVAS.lock().unwrap().as_ref().unwrap().contains_key(&991));
        soltar(991, nb);
        assert!(!ACTIVAS.lock().unwrap().as_ref().unwrap().contains_key(&991));
    }
}
