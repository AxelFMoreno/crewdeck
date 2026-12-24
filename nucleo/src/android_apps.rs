//! Fase 5, Android parte 2 (B2): apps de servidor en un teléfono vinculado. El estado lo tiene el teléfono y llega en el
//! campo `apps` de su medida; aquí se valida, se manda la orden por la cola del agente de equipo y se enseña.
//! La lista de apps es la misma que lleva el APK (`apps.json`): al teléfono solo se le manda el id y las opciones, nunca comandos.

use crate::api::{admin, error, exigir_contrasena, Error, Estado, R};
use crate::equipo_agente as ea;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::net::SocketAddr;
use std::sync::OnceLock;

const LIBRE_MINIMO: i64 = 2 << 30;
const ESTADOS: &[&str] = &["instalando", "encendida", "apagada", "pausada", "error"];

#[derive(Deserialize)]
struct Catalogo {
    apps: Vec<App>,
}

#[derive(Deserialize)]
struct App {
    id: String,
    nombre: String,
    descripcion: String,
    icono: String,
    tamano: i64,
    puerto: u16,
    opciones: Vec<Opcion>,
}

#[derive(Deserialize, serde::Serialize)]
struct Opcion {
    id: String,
    nombre: String,
    tipo: String,
    obligatoria: bool,
    /// Solo se pone al instalar; después se cambia dentro de la app (Navidrome crea su administrador una sola vez).
    #[serde(default)]
    inicial: bool,
}

fn catalogo() -> &'static [App] {
    static C: OnceLock<Vec<App>> = OnceLock::new();
    C.get_or_init(|| serde_json::from_str::<Catalogo>(include_str!("../../android/app/src/main/assets/apps.json")).map(|c| c.apps).unwrap_or_default())
}

fn mal(t: &str) -> Error {
    error(StatusCode::BAD_REQUEST, t)
}

fn choca(t: &str) -> Error {
    error(StatusCode::CONFLICT, t)
}

/// Textos (usuarios): letras, números y `._-`. Secretos: de 8 a 64, sin espacios ni signos que las apps usan para separar.
fn opcion_valida(tipo: &str, v: &str) -> Result<(), &'static str> {
    if tipo == "secreto" {
        let n = v.chars().count();
        if !(8..=64).contains(&n) {
            return Err("debe tener de 8 a 64 caracteres");
        }
        if v.chars().any(|c| c.is_whitespace() || c.is_control() || "|@:,\"'\\{}".contains(c)) {
            return Err("no puede llevar espacios ni | @ : , \" ' \\ { }");
        }
    } else if v.is_empty() || v.len() > 32 || !v.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
        return Err("va con letras sin acento, números, punto, guion o guion bajo (hasta 32)");
    }
    Ok(())
}

/// Separa las opciones en claras y secretas, ya validadas. `completas`: exige las obligatorias (al instalar).
fn separar(a: &App, o: &Map<String, Value>, completas: bool) -> Result<(Map<String, Value>, Map<String, Value>), String> {
    if o.keys().any(|k| !a.opciones.iter().any(|x| &x.id == k)) {
        return Err("Hay una opción que esa app no tiene".into());
    }
    let (mut claras, mut secretas) = (Map::new(), Map::new());
    for x in &a.opciones {
        let v = match o.get(&x.id) {
            None | Some(Value::Null) => "",
            Some(Value::String(s)) => s.as_str(),
            Some(_) => return Err(format!("«{}» debe ser un texto", x.nombre)),
        };
        if v.is_empty() {
            if completas && x.obligatoria {
                return Err(format!("Falta «{}»", x.nombre));
            }
            continue;
        }
        if x.inicial && !completas {
            return Err(format!("«{}» solo se pone al instalar: después se cambia dentro de {}", x.nombre, a.nombre));
        }
        opcion_valida(&x.tipo, v).map_err(|m| format!("«{}» {m}", x.nombre))?;
        if x.tipo == "secreto" { &mut secretas } else { &mut claras }.insert(x.id.clone(), v.into());
    }
    Ok((claras, secretas))
}

fn puerto_valido(p: i64) -> R<u16> {
    if (1024..=65535).contains(&p) {
        Ok(p as u16)
    } else {
        Err(mal("El puerto va de 1024 a 65535"))
    }
}

fn texto(v: &Value, n: usize) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(|s| s.chars().take(n).collect())
}

/// Lo que dice el teléfono, campo a campo: solo apps de la lista y valores del tipo esperado.
fn vista(a: &Value, host: &str, momento: i64) -> Value {
    let num = |v: &Value| v.as_i64().filter(|n| *n >= 0);
    let poner = |o: &mut Value, k: &str, v: Option<Value>| {
        if let Some(v) = v {
            o[k] = v;
        }
    };
    let m = &a["motor"];
    let mut motor = json!({ "estado": m["estado"].as_str().filter(|s| ["no", "preparando", "listo", "error"].contains(s)).unwrap_or("no") });
    poner(&mut motor, "alpine", texto(&m["alpine"], 20).map(Value::from));
    poner(&mut motor, "ocupa", num(&m["ocupa"]).map(Value::from));
    poner(&mut motor, "error", texto(&m["error"], 300).map(Value::from));
    let host = if host.contains(':') { format!("[{host}]") } else { host.to_string() };
    let vacio = vec![];
    let puestas: Vec<Value> = a["apps"]
        .as_array()
        .unwrap_or(&vacio)
        .iter()
        .filter_map(|x| {
            let c = catalogo().iter().find(|c| Some(c.id.as_str()) == x["id"].as_str())?;
            let puerto = x["puerto"].as_u64().filter(|p| (1024..=65535).contains(p)).unwrap_or(c.puerto as u64);
            let mut o = json!({
                "id": c.id, "nombre": c.nombre, "version": texto(&x["version"], 40).unwrap_or_default(),
                "estado": x["estado"].as_str().filter(|s| ESTADOS.contains(s)).unwrap_or("error"),
                "puerto": puerto, "url": format!("http://{host}:{puerto}/"), "ocupa": num(&x["ocupa"]).unwrap_or(0), "al_arrancar": x["al_arrancar"] == true,
            });
            poner(&mut o, "motivo", texto(&x["motivo"], 300).map(Value::from));
            poner(&mut o, "memoria", num(&x["memoria"]).map(Value::from));
            if let Some(f) = x["progreso"]["fase"].as_str().filter(|f| ["descargar", "instalar", "encender"].contains(f)) {
                o["progreso"] = json!({ "fase": f, "porcentaje": num(&x["progreso"]["porcentaje"]).filter(|p| *p <= 100) });
            }
            Some(o)
        })
        .collect();
    let l = &a["limites"];
    let mut r = json!({
        "apto": a["apto"] == true, "motor": motor, "libre": num(&a["libre"]).unwrap_or(0), "momento": momento,
        "limites": { "temperatura_max": num(&l["temperatura_max"]).unwrap_or(45), "solo_enchufado": l["solo_enchufado"] == true, "solo_wifi": l["solo_wifi"] != false },
        "catalogo": catalogo().iter().map(|c| json!({
            "id": c.id, "nombre": c.nombre, "descripcion": c.descripcion, "icono": c.icono, "tamano": c.tamano, "puerto": c.puerto,
            "opciones": c.opciones, "instalada": puestas.iter().any(|p| p["id"] == c.id.as_str()),
        })).collect::<Vec<_>>(),
        "apps": puestas,
    });
    poner(&mut r, "motivo", texto(&a["motivo"], 300).map(Value::from));
    r
}

struct Tel {
    id: i64,
    nombre: String,
    vista: Value,
}

impl Tel {
    fn puesta(&self, app: &str) -> Option<&Value> {
        self.vista["apps"].as_array()?.iter().find(|a| a["id"] == app)
    }

    fn ocupado(&self, puerto: u16, menos: &str) -> R<()> {
        let otra = self.vista["apps"].as_array().is_some_and(|l| l.iter().any(|a| a["puerto"] == puerto && a["id"] != menos));
        if otra {
            return Err(choca(&format!("El puerto {puerto} ya lo usa otra app del teléfono")));
        }
        Ok(())
    }

    async fn mandar(&self, accion: &str, objetivo: Value) -> R<String> {
        ea::ordenar(self.id, accion, &objetivo.to_string(), 20).await.map_err(|m| {
            if m == ea::NO_RESPONDIO || ea::ultimo(self.id).is_err() {
                error(StatusCode::GATEWAY_TIMEOUT, "El teléfono no responde: mira que esté encendido y con wifi")
            } else {
                choca(&m.chars().take(300).collect::<String>())
            }
        })
    }

    fn anotar(&self, e: &Estado, texto: String) {
        crate::bitacora::anotar(e, "equipo", &texto, json!({ "ruta": "equipos", "equipo": self.id }));
    }
}

/// El teléfono y su última medida. 404 si no es un Android vinculado cuya app sepa de apps de servidor.
fn telefono(e: &Estado, id: i64) -> R<Tel> {
    let no = || error(StatusCode::NOT_FOUND, "Ese equipo no existe o su app no puede tener apps de servidor");
    let (nombre, host): (String, String) =
        e.0.datos.c().query_row("SELECT nombre, host FROM equipos WHERE id=?1 AND via='agente'", [id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|_| no())?;
    let u = ea::ultimo_aunque_viejo(id).filter(|u| u.version.starts_with("android-")).ok_or_else(no)?;
    let a = u.apps.as_ref().ok_or_else(no)?;
    Ok(Tel { id, nombre, vista: vista(a, &host, u.momento) })
}

fn de_lista(app: &str) -> R<&'static App> {
    catalogo().iter().find(|a| a.id == app).ok_or_else(|| mal("Esa app no está en la lista"))
}

fn instalada(t: &Tel, app: &str) -> R<(&'static App, bool)> {
    let x = t.puesta(app).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa app no está instalada"))?;
    Ok((de_lista(app)?, x["estado"] == "instalando"))
}

/// Los secretos viajan cifrados con la clave de transporte del equipo (la misma del vigilante).
fn sellados(e: &Estado, id: i64, s: &Map<String, Value>) -> R<Value> {
    if s.is_empty() {
        return Ok(Value::Null);
    }
    let clave = ea::clave_de(e, id).ok_or_else(|| choca("Ese equipo se vinculó con una versión anterior: quítalo y vuelve a vincularlo"))?;
    let (n, c) = ea::sellar(&clave, Value::Object(s.clone()).to_string().as_bytes());
    Ok(json!({ "nonce": n, "datos": c }))
}

type Hecho = R<(StatusCode, Json<Value>)>;

fn empezado(v: Value) -> Hecho {
    Ok((StatusCode::ACCEPTED, Json(v)))
}

pub async fn ver(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    Ok(Json(telefono(&e, id)?.vista))
}

#[derive(Deserialize)]
pub struct Instalar {
    app: String,
    puerto: Option<i64>,
    #[serde(default)]
    opciones: Map<String, Value>,
    #[serde(default)]
    al_arrancar: bool,
}

pub async fn instalar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Instalar>) -> Hecho {
    let yo = admin(&e, &h)?;
    let t = telefono(&e, id)?;
    let a = de_lista(&p.app)?;
    if t.vista["apto"] != true {
        return Err(choca(t.vista["motivo"].as_str().unwrap_or("Este teléfono no puede tener apps")));
    }
    if t.puesta(&a.id).is_some() {
        return Err(choca("Esa app ya está instalada"));
    }
    let (claras, secretas) = separar(a, &p.opciones, true).map_err(|m| mal(&m))?;
    let puerto = puerto_valido(p.puerto.unwrap_or(a.puerto as i64))?;
    t.ocupado(puerto, &a.id)?;
    if t.vista["libre"].as_i64().unwrap_or(0) - a.tamano < LIBRE_MINIMO {
        return Err(choca("No hay espacio: deben quedar 2 GB libres"));
    }
    let secretos = sellados(&e, id, &secretas)?;
    t.mandar("app_instalar", json!({ "app": a.id, "puerto": puerto, "al_arrancar": p.al_arrancar, "opciones": claras, "secretos": secretos })).await?;
    t.anotar(&e, format!("{} instaló {} en {} (puerto {puerto})", yo.usuario, a.nombre, t.nombre));
    empezado(json!({ "app": a.id, "estado": "instalando" }))
}

pub async fn accion(State(e): State<Estado>, h: HeaderMap, Path((id, app, accion)): Path<(i64, String, String)>) -> Hecho {
    let yo = admin(&e, &h)?;
    let hizo = match accion.as_str() {
        "encender" => "encendió",
        "apagar" => "apagó",
        "reiniciar" => "reinició",
        "actualizar" => "actualizó",
        _ => return Err(error(StatusCode::NOT_FOUND, "No existe esa acción")),
    };
    let t = telefono(&e, id)?;
    let (a, instalando) = instalada(&t, &app)?;
    if instalando {
        return Err(choca("Espera a que termine de instalarse"));
    }
    t.mandar(&format!("app_{accion}"), json!({ "app": a.id })).await?;
    t.anotar(&e, format!("{} {hizo} {} en {}", yo.usuario, a.nombre, t.nombre));
    empezado(json!({ "app": a.id }))
}

#[derive(Deserialize)]
pub struct Cambiar {
    puerto: Option<i64>,
    #[serde(default)]
    opciones: Map<String, Value>,
    al_arrancar: Option<bool>,
}

pub async fn cambiar(State(e): State<Estado>, h: HeaderMap, Path((id, app)): Path<(i64, String)>, Json(p): Json<Cambiar>) -> Hecho {
    let yo = admin(&e, &h)?;
    let t = telefono(&e, id)?;
    let (a, instalando) = instalada(&t, &app)?;
    if instalando {
        return Err(choca("Espera a que termine de instalarse"));
    }
    let (claras, secretas) = separar(a, &p.opciones, false).map_err(|m| mal(&m))?;
    let mut o = json!({ "app": a.id, "opciones": claras, "secretos": sellados(&e, id, &secretas)? });
    if let Some(p) = p.puerto {
        let p = puerto_valido(p)?;
        t.ocupado(p, &a.id)?;
        o["puerto"] = p.into();
    }
    if let Some(x) = p.al_arrancar {
        o["al_arrancar"] = x.into();
    }
    t.mandar("app_cambiar", o).await?;
    t.anotar(&e, format!("{} cambió los ajustes de {} en {}", yo.usuario, a.nombre, t.nombre));
    empezado(json!({ "app": a.id }))
}

#[derive(Deserialize)]
pub struct Quitar {
    mi_contrasena: String,
    #[serde(default)]
    borrar_datos: bool,
}

pub async fn quitar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path((id, app)): Path<(i64, String)>, Json(p): Json<Quitar>) -> Hecho {
    let yo = admin(&e, &h)?;
    let t = telefono(&e, id)?;
    let (a, _) = instalada(&t, &app)?;
    exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    t.mandar("app_quitar", json!({ "app": a.id, "borrar_datos": p.borrar_datos })).await?;
    t.anotar(&e, format!("{} quitó {} de {} ({})", yo.usuario, a.nombre, t.nombre, if p.borrar_datos { "con sus datos" } else { "sus datos se conservan" }));
    empezado(json!({ "app": a.id }))
}

pub async fn registro(State(e): State<Estado>, h: HeaderMap, Path((id, app)): Path<(i64, String)>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let t = telefono(&e, id)?;
    let (a, _) = instalada(&t, &app)?;
    let s = t.mandar("app_registro", json!({ "app": a.id })).await?;
    let l: Vec<&str> = s.lines().collect();
    Ok(Json(json!({ "lineas": l[l.len().saturating_sub(200)..] })))
}

#[derive(Deserialize)]
pub struct Limites {
    temperatura_max: i64,
    #[serde(default)]
    solo_enchufado: bool,
    #[serde(default)]
    solo_wifi: bool,
}

pub async fn limites(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Limites>) -> Hecho {
    let yo = admin(&e, &h)?;
    let t = telefono(&e, id)?;
    if !(35..=50).contains(&p.temperatura_max) {
        return Err(mal("La temperatura va de 35 a 50"));
    }
    t.mandar("apps_limites", json!({ "temperatura_max": p.temperatura_max, "solo_enchufado": p.solo_enchufado, "solo_wifi": p.solo_wifi })).await?;
    t.anotar(&e, format!("{} cambió los límites de las apps de {}: {} °C{}{}", yo.usuario, t.nombre, p.temperatura_max,
        if p.solo_enchufado { ", solo enchufado" } else { "" }, if p.solo_wifi { ", solo con wifi" } else { "" }));
    empezado(json!({}))
}

#[derive(Deserialize)]
pub struct QuitarTodo {
    mi_contrasena: String,
}

pub async fn quitar_todo(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<QuitarTodo>) -> Hecho {
    let yo = admin(&e, &h)?;
    let t = telefono(&e, id)?;
    exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    t.mandar("apps_quitar_todo", json!({})).await?;
    t.anotar(&e, format!("{} quitó de {} todas las apps, sus datos y el motor", yo.usuario, t.nombre));
    empezado(json!({}))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn o(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn la_lista_del_apk_vale() {
        assert!(!catalogo().is_empty());
        for a in catalogo() {
            assert!(a.id.chars().all(|c| c.is_ascii_lowercase()) && a.puerto >= 1024 && a.tamano > 0 && a.icono.starts_with("i-"));
            // Solo entran apps con contraseña: escuchan en el wifi de casa.
            assert!(a.opciones.iter().any(|x| x.tipo == "secreto" && x.obligatoria), "{}", a.id);
        }
    }

    #[test]
    fn opciones() {
        let a = &catalogo()[0];
        let (c, s) = separar(a, &o(json!({ "usuario": "ana", "contrasena": "larga-y-buena" })), true).unwrap();
        assert!(c["usuario"] == "ana" && !c.contains_key("contrasena") && s["contrasena"] == "larga-y-buena");
        assert_eq!(separar(a, &o(json!({ "usuario": "ana" })), true).unwrap_err(), "Falta «Contraseña»");
        assert!(separar(a, &o(json!({ "contrasena": "otra-distinta" })), false).is_ok());
        for malo in [json!({ "usuario": "a b" }), json!({ "usuario": "a:b" }), json!({ "contrasena": "corta" }), json!({ "contrasena": "con@/:rw|x:y" }), json!({ "orden": "sh" }), json!({ "usuario": 3 })] {
            assert!(separar(a, &o(malo.clone()), false).is_err(), "{malo}");
        }
    }

    #[test]
    fn la_contrasena_inicial_no_se_cambia_desde_aqui() {
        let a = catalogo().iter().find(|a| a.id == "navidrome").unwrap();
        let x = o(json!({ "contrasena": "larga-y-buena" }));
        assert!(separar(a, &x, true).is_ok());
        assert!(separar(a, &x, false).unwrap_err().ends_with("dentro de Navidrome"));
        assert!(separar(a, &o(json!({})), false).is_ok());
    }

    #[test]
    fn lo_que_manda_el_telefono_se_filtra() {
        let v = vista(&json!({
            "apto": true, "motor": { "estado": "listo", "alpine": "3.25.1" }, "libre": 9, "limites": { "temperatura_max": 40, "solo_wifi": false },
            "apps": [{ "id": "dufs", "estado": "rara", "puerto": 80, "nombre": "<b>", "url": "http://otro/", "contrasena": "x", "progreso": { "fase": "instalar", "porcentaje": null } }, { "id": "otra" }],
        }), "192.168.0.9", 7);
        let a = v["apps"].as_array().unwrap();
        assert_eq!(a.len(), 1);
        assert!(a[0]["nombre"] == "Dufs" && a[0]["url"] == "http://192.168.0.9:5000/" && a[0]["estado"] == "error" && a[0].get("contrasena").is_none());
        assert!(a[0]["progreso"]["porcentaje"].is_null() && v["momento"] == 7 && v["limites"]["solo_wifi"] == false && v["limites"]["temperatura_max"] == 40);
        assert!(v["catalogo"][0]["instalada"] == true && v["catalogo"][0].get("orden").is_none());
    }
}
