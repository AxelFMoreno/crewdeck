//! Acceso desde fuera automático (encargo 65): con un token de API de Cloudflare, Crewdeck crea (o reutiliza) su
//! túnel, le pone las rutas (panel, «Mis apps», chat), crea los registros DNS y lo activa como el modo manual.
//! El token de API se usa una vez y no se guarda; solo quedan el id de la cuenta y del túnel (no son secretos).
//! Se habla con la API con `curl`, pasándole la configuración por la entrada estándar: el token nunca va en la
//! línea de órdenes. Permisos que necesita el token: Cuenta → Cloudflare Tunnel: Editar; Zona → DNS: Editar.

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;

const AJUSTE: &str = "tunel_cf";

fn base() -> String {
    std::env::var("CREWDECK_CF_API").ok().filter(|u| u.starts_with("http")).unwrap_or_else(|| "https://api.cloudflare.com/client/v4".into())
}

fn citar(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r"))
}

/// Un token de API de Cloudflare: 40 caracteres en los de ahora; se acepta un margen.
pub(crate) fn api_token_valido(t: &str) -> bool {
    (30..=200).contains(&t.len()) && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Ids de Cloudflare (cuenta, zona, túnel, registro): hexadecimal o UUID. Van en la URL.
fn id_valido(s: &str) -> bool {
    (16..=64).contains(&s.len()) && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// Los nombres donde puede estar la zona de un dominio: `a.b.ejemplo.com` → `a.b.ejemplo.com`, `b.ejemplo.com`, `ejemplo.com`.
pub(crate) fn zonas_posibles(d: &str) -> Vec<String> {
    let p: Vec<&str> = d.split('.').collect();
    (0..p.len().saturating_sub(1)).map(|i| p[i..].join(".")).collect()
}

fn explicar(v: &Value) -> String {
    let e = &v["errors"][0];
    match e["code"].as_i64() {
        Some(10000) | Some(9109) => "El token no tiene permiso para esto: necesita Cuenta → Cloudflare Tunnel: Editar y Zona → DNS: Editar".into(),
        Some(1000) | Some(6003) | Some(6111) => "Cloudflare no acepta ese token: revisa que copiaste el token de API entero (no el ID ni el token del túnel)".into(),
        _ => format!("Cloudflare dijo: {}", e["message"].as_str().unwrap_or("error sin detalle")),
    }
}

/// Una llamada a la API. Devuelve `result` si `success`.
async fn cf(token: &str, metodo: &str, ruta: &str, cuerpo: Option<&Value>) -> Result<Value, String> {
    use tokio::io::AsyncWriteExt;
    let mut conf = format!(
        "url = {}\nrequest = {metodo}\nheader = {}\nheader = \"Content-Type: application/json\"\nsilent\nshow-error\nmax-time = 30\n",
        citar(&format!("{}{ruta}", base())),
        citar(&format!("Authorization: Bearer {token}")),
    );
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
        .map_err(|_| "Falta curl en el equipo".to_string())?;
    if let Some(mut si) = h.stdin.take() {
        si.write_all(conf.as_bytes()).await.map_err(|x| x.to_string())?;
    }
    let o = h.wait_with_output().await.map_err(|x| x.to_string())?;
    let v: Value = serde_json::from_slice(&o.stdout).map_err(|_| {
        let err = String::from_utf8_lossy(&o.stderr);
        format!("No se pudo hablar con Cloudflare: {}", err.lines().last().unwrap_or("sin respuesta").replace(token, "[token]"))
    })?;
    if v["success"] == true {
        Ok(v["result"].clone())
    } else {
        Err(explicar(&v))
    }
}

/// La zona (id, cuenta) donde vive un dominio.
async fn zona(token: &str, d: &str) -> Result<(String, String), String> {
    for n in zonas_posibles(d) {
        let r = cf(token, "GET", &format!("/zones?name={n}"), None).await?;
        if let Some(z) = r.as_array().and_then(|l| l.first()) {
            let (id, cuenta) = (z["id"].as_str().unwrap_or(""), z["account"]["id"].as_str().unwrap_or(""));
            if id_valido(id) && id_valido(cuenta) {
                return Ok((id.to_string(), cuenta.to_string()));
            }
        }
    }
    Err(format!("{d} no está en ninguna zona de tu cuenta de Cloudflare (o el token no puede verla)"))
}

/// Las rutas del túnel: cada dominio a su servicio local, y lo demás 404.
pub(crate) fn rutas(l: &[(String, String)]) -> Value {
    let mut v: Vec<Value> = l.iter().map(|(h, s)| json!({ "hostname": h, "service": s })).collect();
    v.push(json!({ "service": "http_status:404" }));
    json!({ "config": { "ingress": v } })
}

/// El registro DNS que ya tiene un dominio: None si no hay; Some(registro) si es el CNAME de un túnel.
/// Un registro que no es de un túnel no se toca: error, antes de crear nada.
async fn dns_actual(token: &str, zona: &str, host: &str) -> Result<Option<Value>, String> {
    let hay = cf(token, "GET", &format!("/zones/{zona}/dns_records?name={host}"), None).await?;
    match hay.as_array().map(|l| l.as_slice()).unwrap_or_default() {
        [] => Ok(None),
        [r] if r["type"] == "CNAME" && r["content"].as_str().is_some_and(|c| c.ends_with(".cfargotunnel.com")) => Ok(Some(r.clone())),
        _ => Err(format!("{host} ya tiene un registro DNS en Cloudflare que no es de un túnel: bórralo allí o elige otro nombre")),
    }
}

/// Crea o corrige el CNAME de un dominio hacia el túnel.
async fn dns(token: &str, zona: &str, host: &str, tunel: &str, actual: Option<&Value>) -> Result<(), String> {
    let destino = format!("{tunel}.cfargotunnel.com");
    let cuerpo = json!({ "type": "CNAME", "name": host, "content": destino, "proxied": true, "comment": "Crewdeck (acceso desde fuera)" });
    match actual {
        None => cf(token, "POST", &format!("/zones/{zona}/dns_records"), Some(&cuerpo)).await.map(|_| ()),
        Some(r) if r["content"] == destino.as_str() && r["proxied"] == true => Ok(()),
        Some(r) => {
            let id = r["id"].as_str().filter(|x| id_valido(x)).ok_or("Cloudflare devolvió un registro sin id")?;
            cf(token, "PUT", &format!("/zones/{zona}/dns_records/{id}"), Some(&cuerpo)).await.map(|_| ())
        }
    }
}

#[derive(Deserialize)]
pub struct Automatico {
    api_token: String,
    #[serde(default)]
    dominio: String,
    #[serde(default)]
    dominio_apps: Option<String>,
    #[serde(default)]
    dominio_chat: Option<String>,
    mi_contrasena: String,
}

/// `POST /api/tunel/automatico`.
pub async fn automatico(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Automatico>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let t = p.api_token.trim();
    if !api_token_valido(t) {
        return Err(error(StatusCode::BAD_REQUEST, "Eso no parece un token de API de Cloudflare: créalo en Mi perfil → Tokens de API (o Administrar cuenta → Tokens de API) y cópialo entero"));
    }
    let (dominio, apps, chat) = crate::tunel::dominios(&p.dominio, p.dominio_apps.as_deref(), p.dominio_chat.as_deref()).map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    let mal = |m: String| error(StatusCode::BAD_GATEWAY, &m);
    // Tokens de usuario (Mi perfil → Tokens de API) o de cuenta (Administrar cuenta → Tokens de API): los de cuenta no
    // pasan por /user/tokens/verify (prueba real del 25-dic: «no acepta ese token» con uno bueno); se comprueban con su cuenta.
    let de_usuario = cf(t, "GET", "/user/tokens/verify", None).await;
    if let Ok(v) = &de_usuario {
        if v["status"] != "active" {
            return Err(error(StatusCode::BAD_REQUEST, "Ese token de Cloudflare no está activo"));
        }
    }
    let panel = format!("http://localhost:{}", e.0.config.puerto);
    let mut hosts: Vec<(String, String)> = vec![];
    if !dominio.is_empty() {
        hosts.push((dominio.clone(), panel.clone()));
    }
    if let Some(a) = &apps {
        hosts.push((a.clone(), format!("http://localhost:{}", crate::intermediario::puerto(&e))));
    }
    if let Some(c) = &chat {
        hosts.push((c.clone(), panel.clone()));
    }
    // Todos los dominios en zonas de la misma cuenta (el túnel es de una cuenta).
    let mut zonas = vec![];
    for (hst, _) in &hosts {
        match zona(t, hst).await {
            Ok(z) => zonas.push(z),
            // Si tampoco ve las zonas, el problema es el token: se da el error de la comprobación.
            Err(m) => return Err(mal(de_usuario.as_ref().err().cloned().unwrap_or(m))),
        }
    }
    let cuenta = zonas[0].1.clone();
    if de_usuario.is_err() {
        let v = cf(t, "GET", &format!("/accounts/{cuenta}/tokens/verify"), None).await.map_err(mal)?;
        if v["status"] != "active" {
            return Err(error(StatusCode::BAD_REQUEST, "Ese token de Cloudflare no está activo"));
        }
    }
    if zonas.iter().any(|z| z.1 != cuenta) {
        return Err(error(StatusCode::BAD_REQUEST, "Los dominios están en cuentas de Cloudflare distintas: usa dominios de una sola cuenta"));
    }
    // Antes de crear nada: que ningún dominio tenga ya un registro ajeno.
    let mut actuales = vec![];
    for ((hst, _), (z, _)) in hosts.iter().zip(&zonas) {
        actuales.push(dns_actual(t, z, hst).await.map_err(mal)?);
    }
    // El túnel de Crewdeck: el de la vez anterior si sigue vivo en esa cuenta; si no, uno nuevo.
    let previo = e.0.datos.ajuste(AJUSTE).and_then(|s| s.split_once(':').map(|(a, b)| (a.to_string(), b.to_string()))).filter(|(a, b)| *a == cuenta && id_valido(b));
    let mut tunel = None;
    if let Some((_, id)) = previo {
        if let Ok(x) = cf(t, "GET", &format!("/accounts/{cuenta}/cfd_tunnel/{id}"), None).await {
            if x["deleted_at"].is_null() {
                tunel = Some(id);
            }
        }
    }
    let tunel = match tunel {
        Some(id) => id,
        None => {
            use rand::Rng;
            let nombre = format!("crewdeck-{:04x}", rand::thread_rng().gen::<u16>());
            let x = cf(t, "POST", &format!("/accounts/{cuenta}/cfd_tunnel"), Some(&json!({ "name": nombre, "config_src": "cloudflare" }))).await.map_err(mal)?;
            let id = x["id"].as_str().filter(|x| id_valido(x)).ok_or_else(|| mal("Cloudflare no devolvió el túnel".into()))?.to_string();
            let _ = e.0.datos.poner_ajuste(AJUSTE, &format!("{cuenta}:{id}"));
            id
        }
    };
    cf(t, "PUT", &format!("/accounts/{cuenta}/cfd_tunnel/{tunel}/configurations"), Some(&rutas(&hosts))).await.map_err(mal)?;
    for (((hst, _), (z, _)), actual) in hosts.iter().zip(&zonas).zip(&actuales) {
        dns(t, z, hst, &tunel, actual.as_ref()).await.map_err(mal)?;
    }
    let token_tunel = cf(t, "GET", &format!("/accounts/{cuenta}/cfd_tunnel/{tunel}/token"), None).await.map_err(mal)?;
    let token_tunel = token_tunel.as_str().ok_or_else(|| mal("Cloudflare no devolvió el token del túnel".into()))?.to_string();
    crate::bitacora::anotar(&e, "sistema", &format!("{} configuró Cloudflare automáticamente (túnel {tunel}, {} dominios)", yo.usuario, hosts.len()), json!({ "ruta": "ajustes" }));
    crate::tunel::activar_con(&e, &yo.usuario, &token_tunel, &dominio, apps.as_deref(), chat.as_deref()).await
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn zonas_y_rutas() {
        assert_eq!(zonas_posibles("crew.casa.ejemplo.com"), vec!["crew.casa.ejemplo.com", "casa.ejemplo.com", "ejemplo.com"]);
        assert!(zonas_posibles("com").is_empty());
        let r = rutas(&[("a.ejemplo.com".into(), "http://localhost:8080".into())]);
        assert_eq!(r["config"]["ingress"][0]["hostname"], "a.ejemplo.com");
        assert_eq!(r["config"]["ingress"][1]["service"], "http_status:404");
        assert!(api_token_valido(&"a".repeat(40)) && !api_token_valido("corto") && !api_token_valido(&format!("{}\nurl = x", "a".repeat(40))));
        assert!(id_valido("023e105f4ecef8ad9ca31a8372d0c353") && id_valido("c1744f8b-faa1-48a4-9e5c-02ac921467fa") && !id_valido("../../x"));
        assert!(citar("a\"b\nc").starts_with("\"a\\\"b\\nc"));
    }
}
