//! Pasar Crewdeck de un teléfono a una computadora (Crewdeck Lite, hito L4; contrato en PLAN-FASE5, parte 3).
//!
//! La computadora nueva, en su primer arranque, espera con un código de traspaso de un solo uso. El núcleo del teléfono le
//! manda el **paquete cifrado** de siempre (`respaldo::paquete_cifrado`) y recibe un código de agente de equipo para
//! vincularse después. La contraseña del paquete se escribe en la computadora: nunca pasa por la red.

use crate::api::{admin, error, Estado, R};
use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const DURA: Duration = Duration::from_secs(30 * 60);
const DURA_VINCULAR: Duration = Duration::from_secs(24 * 3600);
/// El archivo que deja el teléfono para su app: a dónde se fue y con qué código vincularse.
pub(crate) const ARCHIVO_APP: &str = "traspaso";

struct Espera {
    codigo: String,
    hasta: Instant,
    recibido: Option<(String, u64)>,
}

static ESPERA: Mutex<Option<Espera>> = Mutex::new(None);

fn con<T>(f: impl FnOnce(&mut Option<Espera>) -> T) -> T {
    f(&mut ESPERA.lock().unwrap_or_else(|x| x.into_inner()))
}

/// Mayúsculas, sin espacios ni guiones (se dicta en voz alta o se copia con espacios).
fn limpio(c: &str) -> String {
    c.chars().filter(|c| !c.is_whitespace() && *c != '-').collect::<String>().to_uppercase()
}

fn codigo_nuevo() -> String {
    use rand::Rng;
    const LETRAS: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let mut r = rand::thread_rng();
    (0..8).map(|_| LETRAS[r.gen_range(0..LETRAS.len())] as char).collect()
}

/// Comparación en tiempo constante (el código protege una ruta sin sesión).
fn iguales(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |x, (p, q)| x | (p ^ q)) == 0
}

fn ya_configurado() -> crate::api::Error {
    error(StatusCode::CONFLICT, "Este Crewdeck ya está configurado: el traspaso solo se recibe en uno recién instalado")
}

/// Direcciones de la red de casa de este equipo (sin las de Docker, libvirt ni VPN).
fn direcciones(puerto: u16) -> Vec<String> {
    let o = std::process::Command::new("ip").args(["-4", "-o", "addr", "show"]).output();
    let s = o.map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let mut v: Vec<String> = s
        .lines()
        .filter_map(|l| {
            let mut p = l.split_whitespace();
            let nombre = p.nth(1)?;
            if ["lo", "docker", "br-", "veth", "virbr", "wg", "tun", "tailscale", "cni", "flannel"].iter().any(|x| nombre.starts_with(x)) {
                return None;
            }
            let ip: std::net::Ipv4Addr = l.split_whitespace().skip_while(|w| *w != "inet").nth(1)?.split('/').next()?.parse().ok()?;
            (ip.is_private() && !ip.is_loopback()).then(|| format!("http://{ip}:{puerto}"))
        })
        .collect();
    v.dedup();
    v
}

// ---------- En la computadora nueva ----------

#[derive(Deserialize)]
pub struct PedidoEsperar {
    codigo: String,
}

pub async fn esperar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<PedidoEsperar>) -> R<Json<Value>> {
    if crate::plataforma::es_android() {
        return Err(error(StatusCode::CONFLICT, "Un teléfono no recibe traspasos: pasa los datos a una computadora"));
    }
    if e.0.datos.hay_usuarios() {
        return Err(ya_configurado());
    }
    crate::respaldo::puede_restaurar(&e, &h, dir.ip(), Some(&p.codigo))?;
    let codigo = codigo_nuevo();
    con(|x| *x = Some(Espera { codigo: codigo.clone(), hasta: Instant::now() + DURA, recibido: None }));
    Ok(Json(json!({ "codigo": codigo, "caduca_en": DURA.as_secs(), "direcciones": direcciones(e.0.config.puerto) })))
}

pub async fn ver(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap) -> R<Json<Value>> {
    if e.0.datos.hay_usuarios() {
        return Ok(Json(json!({ "estado": "nada" })));
    }
    let c = h.get("x-crewdeck-codigo").and_then(|v| v.to_str().ok()).map(String::from);
    crate::respaldo::puede_restaurar(&e, &h, dir.ip(), c.as_deref())?;
    Ok(Json(con(|x| match x {
        Some(Espera { recibido: Some((id, _)), .. }) if id.is_empty() => json!({ "estado": "recibiendo" }),
        Some(Espera { recibido: Some((id, tam)), .. }) => json!({ "estado": "recibido", "id": id, "tam": tam }),
        Some(w) if w.hasta > Instant::now() => json!({ "estado": "esperando", "caduca_en": (w.hasta - Instant::now()).as_secs() }),
        _ => json!({ "estado": "nada" }),
    })))
}

/// Lo llama el núcleo del teléfono, sin sesión: lo protege el código de traspaso (un solo uso, 30 min).
pub async fn recibir(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, cuerpo: Body) -> R<Json<Value>> {
    if e.0.datos.hay_usuarios() {
        return Err(ya_configurado());
    }
    if crate::api::bloqueado(&e, dir.ip()) {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Demasiados intentos. Espera 15 minutos."));
    }
    let dado = limpio(h.get("x-crewdeck-traspaso").and_then(|v| v.to_str().ok()).unwrap_or(""));
    let vale = con(|x| match x {
        Some(w) if iguales(&w.codigo, &dado) && !dado.is_empty() => {
            if w.recibido.is_some() {
                Err("Ese código de traspaso ya se usó: pide otro en la computadora")
            } else if w.hasta <= Instant::now() {
                Err("Ese código de traspaso caducó: pide otro en la computadora")
            } else {
                // Se marca ya, para que dos envíos a la vez no entren los dos.
                w.recibido = Some((String::new(), 0));
                Ok(())
            }
        }
        _ => Err("Ese código de traspaso no coincide con el que enseña la computadora"),
    });
    if let Err(m) = vale {
        crate::api::anotar_fallo(&e, dir.ip());
        return Err(error(StatusCode::FORBIDDEN, m));
    }
    match crate::respaldo::guardar_subida(&e, cuerpo).await {
        Ok((id, tam)) => {
            con(|x| if let Some(w) = x { w.recibido = Some((id, tam)) });
            let vincular = crate::equipo_agente::nuevo_codigo_durante("", DURA_VINCULAR);
            Ok(Json(json!({ "ok": true, "tam": tam, "vincular": vincular })))
        }
        Err(m) => {
            // Un envío que falla a medias no gasta el código.
            con(|x| if let Some(w) = x { w.recibido = None });
            Err(error(StatusCode::BAD_REQUEST, &m))
        }
    }
}

// ---------- En el teléfono ----------

#[derive(Deserialize)]
pub struct PedidoEnviar {
    direccion: String,
    /// El código de traspaso que enseña la computadora (`codigo_traspaso`; `codigo` es el TOTP de quien envía, como
    /// en el resto de las confirmaciones).
    #[serde(default)]
    codigo_traspaso: String,
    contrasena: String,
    #[serde(default)]
    chats: bool,
    /// El paquete lleva todos los secretos: con una sesión robada no basta (segunda auditoría).
    #[serde(default)]
    mi_contrasena: String,
    #[serde(default)]
    codigo: String,
}

fn citar(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r"))
}

/// `http://host[:puerto]` sin ruta (la de la computadora que enseña su asistente).
fn direccion_valida(d: &str) -> Option<String> {
    let d = d.trim().trim_end_matches('/');
    let resto = d.strip_prefix("http://").or_else(|| d.strip_prefix("https://"))?;
    (!resto.is_empty() && d.len() <= 200 && resto.chars().all(|c| c.is_ascii_alphanumeric() || ".:-[]".contains(c))).then(|| d.to_string())
}

pub async fn enviar(State(e): State<Estado>, axum::extract::ConnectInfo(dir): axum::extract::ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Json(p): Json<PedidoEnviar>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_reautenticacion(&e, dir.ip(), &yo, &p.mi_contrasena, &p.codigo)?;
    if !crate::plataforma::es_android() {
        return Err(error(StatusCode::CONFLICT, "El traspaso es para pasar un Crewdeck de un teléfono a una computadora. Entre computadoras usa Respaldo"));
    }
    let Some(destino) = direccion_valida(&p.direccion) else {
        return Err(error(StatusCode::BAD_REQUEST, "Escribe la dirección que enseña la computadora, como http://192.168.0.10:8080"));
    };
    let codigo = limpio(&p.codigo_traspaso);
    if codigo.len() != 8 || !codigo.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(error(StatusCode::BAD_REQUEST, "El código de traspaso tiene 8 letras y números: sale en la computadora"));
    }
    if p.contrasena.chars().count() < crate::respaldo::MIN_CONTRASENA {
        return Err(error(StatusCode::BAD_REQUEST, &format!("La contraseña del respaldo debe tener al menos {} caracteres", crate::respaldo::MIN_CONTRASENA)));
    }
    // Antes de preparar nada: que sea un Crewdeck, que no sea otro teléfono y que esté esperando.
    let estado = crate::modo_equipo::http(&format!("{destino}/api/estado"), None, None, 10)
        .await
        .map_err(|m| error(StatusCode::BAD_GATEWAY, &format!("No llego a esa computadora ({m}). Revisa la dirección y que estéis en el mismo wifi")))?;
    if estado["version"].is_null() {
        return Err(error(StatusCode::BAD_GATEWAY, "Esa dirección no es un Crewdeck"));
    }
    if estado["plataforma"] == "android" {
        return Err(error(StatusCode::CONFLICT, "Esa dirección es otro teléfono: el traspaso va a una computadora"));
    }
    if estado["primer_arranque"] != true {
        return Err(error(StatusCode::CONFLICT, "Esa computadora ya está configurada: el traspaso solo va a un Crewdeck recién instalado"));
    }
    let (id, resumen, tam) = crate::respaldo::paquete_cifrado(&e, &p.contrasena, p.chats, p.chats).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    let paquete = crate::respaldo::ruta_paquete(&e, &id);
    let r = subir(&destino, &codigo, &paquete).await;
    let _ = std::fs::remove_file(&paquete);
    let v = r.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    let vincular = v["vincular"].as_str().unwrap_or("").to_string();
    // Para la app: cuando la computadora termine de restaurar, el teléfono se vincula a ella y deja de ser servidor.
    if let Err(m) = dejar_para_app(&e.0.config.datos, &json!({ "servidor": destino, "codigo": vincular })) {
        eprintln!("No se pudo dejar el traspaso para la app: {m}");
    }
    Ok(Json(json!({ "ok": true, "tam": tam, "resumen": resumen, "servidor": destino })))
}

/// Manda el paquete con curl. El código va en la configuración por la entrada estándar: no sale en la lista de procesos.
async fn subir(destino: &str, codigo: &str, paquete: &std::path::Path) -> Result<Value, String> {
    use tokio::io::AsyncWriteExt;
    let conf = format!(
        "url = {}\nsilent\nshow-error\nmax-time = 1800\nheader = \"Content-Type: application/octet-stream\"\nheader = {}\ndata-binary = {}\nwrite-out = \"\\n%{{http_code}}\"\n",
        citar(&format!("{destino}/api/traspaso/recibir")),
        citar(&format!("X-Crewdeck-Traspaso: {codigo}")),
        citar(&format!("@{}", paquete.display())),
    );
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
    let (cuerpo, codigo_http) = t.rsplit_once('\n').unwrap_or(("", t.as_ref()));
    let v: Value = serde_json::from_str(cuerpo).unwrap_or(Value::Null);
    match codigo_http.trim() {
        c if c.starts_with('2') && v["vincular"].is_string() => Ok(v),
        "000" | "" => Err(format!("Se cortó el envío a la computadora: {}", String::from_utf8_lossy(&o.stderr).trim())),
        _ => Err(v["error"].as_str().unwrap_or("La computadora no aceptó el paquete").to_string()),
    }
}

fn dejar_para_app(dir: &std::path::Path, v: &Value) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let t = dir.join(format!("{ARCHIVO_APP}.nuevo"));
    let _ = std::fs::remove_file(&t);
    let mut a = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&t)?;
    a.write_all(v.to_string().as_bytes())?;
    drop(a);
    std::fs::rename(&t, dir.join(ARCHIVO_APP))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn direcciones_y_codigos() {
        assert_eq!(direccion_valida(" http://192.168.0.10:8080/ ").as_deref(), Some("http://192.168.0.10:8080"));
        assert_eq!(direccion_valida("https://casa.local").as_deref(), Some("https://casa.local"));
        for mala in ["192.168.0.10:8080", "http://", "ftp://x", "http://x/api", "http://x y", "http://a\"b", "http://x\nurl = http://otro"] {
            assert!(direccion_valida(mala).is_none(), "{mala}");
        }
        assert_eq!(limpio(" abcd-efgh "), "ABCDEFGH");
        assert!(iguales("ABCDEFGH", "ABCDEFGH") && !iguales("ABCDEFGH", "ABCDEFGX") && !iguales("ABC", "ABCD"));
        let c = codigo_nuevo();
        assert!(c.len() == 8 && !c.contains(['0', 'O', '1', 'I', 'L']));
    }

    #[test]
    fn citar_no_deja_escapar() {
        // Nada del código ni de la ruta puede añadir otra línea a la configuración de curl.
        assert_eq!(citar("a\"b\nurl = x"), "\"a\\\"b\\nurl = x\"");
    }
}
