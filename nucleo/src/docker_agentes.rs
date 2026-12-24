//! `crewdeck-docker` (2026-12-24, decisión del proyecto): los agentes usan el Docker de este servidor sin tener el socket
//! (con él podrían montar el disco entero y saltarse todo). Lo piden a Crewdeck, como `crewdeck-vm`:
//!
//! - **Nivel por agente** (`docker_agentes.nivel`): `prohibido` (por defecto), `ver` (lista, estado y registros, con
//!   lo que parece una clave tapado) y `controlar` (además iniciar, detener y reiniciar).
//! - **Crear con plantilla** (`docker_agentes.crear`): instalar una app de la tienda tal como viene, solo si no pide
//!   permisos delicados y sus puertos están libres. Cada instalación se aprueba en la sala con el **PIN**.
//! - Nunca ve ni toca lo de Crewdeck (agentes, proxy, complementos). Si el turno lo pidió un miembro, lo que cambia
//!   algo pasa por aprobación (como en las VMs). Todo queda en la bitácora.

use crate::api::{admin, error, Estado, R};
use crate::peticiones::Agente;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};

pub const NIVELES: [&str; 3] = ["prohibido", "ver", "controlar"];

/// El programa que usa el agente (Node, como `crewdeck-ssh`).
pub const CLIENTE: &str = r#"#!/usr/bin/env node
// crewdeck-docker: usa el Docker de este servidor a través de Crewdeck (según tu permiso).
const http = require('http');
const a = process.argv.slice(2);
function uso() {
  console.error([
    'Uso: crewdeck-docker lista',
    '     crewdeck-docker estado "<contenedor>"',
    '     crewdeck-docker registros "<contenedor>" [líneas]',
    '     crewdeck-docker iniciar|detener|reiniciar "<contenedor>"',
    '     crewdeck-docker plantillas [texto]',
    '     crewdeck-docker equipos',
    '     crewdeck-docker crear "<app>" [--tienda <número>] [--equipo "<nombre>"]',
    '     crewdeck-docker crear --codigo "<enlace de GitHub o Forgejo>" [--version <etiqueta>] [--equipo "<nombre>"]',
  ].join('\n'));
  process.exit(2);
}
if (!a.length) uso();
if (a[0] === 'crear') console.error('Pidiendo a Crewdeck… (instalar pide aprobación con PIN: espera a que respondan en el chat)');
const d = JSON.stringify({ args: a });
const r = http.request({ socketPath: '/run/crewdeck/nucleo.sock', path: '/docker', method: 'POST',
  headers: { 'content-type': 'application/json', 'content-length': Buffer.byteLength(d) } }, (res) => {
  const partes = [];
  res.on('data', (c) => partes.push(c));
  res.on('end', () => {
    let v;
    try { v = JSON.parse(Buffer.concat(partes).toString()); } catch { v = { error: 'HTTP ' + res.statusCode }; }
    if (v.uso) uso();
    if (v.error) { console.error(v.error); process.exit(1); }
    console.log(v.texto);
  });
});
r.on('error', (e) => { console.error('No se pudo hablar con Crewdeck: ' + e.message); process.exit(1); });
r.write(d);
r.end();
"#;

/// Lo que va en sus reglas si tiene algún permiso.
pub const REGLAS: &str = "\n# Docker de este servidor\n\nNo tienes Docker dentro de tu contenedor: usa `/run/crewdeck/crewdeck-docker`. Con permiso de ver: `lista`, `estado \"<contenedor>\"` y `registros \"<contenedor>\" [líneas]` (lo que parece una clave sale tapado). Con permiso de controlar, además: `iniciar`, `detener` y `reiniciar \"<contenedor>\"`. Con permiso de crear: `plantillas [texto]` (las apps de la tienda) y `crear \"<app>\" [--tienda <n>]`, que la instala tal como viene y pide aprobación con PIN en la sala: espera la respuesta. Con `equipos` ves los otros equipos vinculados por SSH y con `--equipo \"<nombre>\"` la instalas en uno de ellos (también con aprobación y PIN). Con `crear --codigo \"<enlace de GitHub o Forgejo>\" [--version <etiqueta>]` Crewdeck baja el código, lo analiza y, si no ve nada que lo impida, pide aprobación con PIN para construirla e instalarla; tú solo recibes el resultado del análisis (no el código). Los contenedores de Crewdeck no se ven. Detén o reinicia solo lo que te piden o lo que estás revisando, y di siempre qué hiciste.\n";

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS docker_agentes (
           agente INTEGER PRIMARY KEY REFERENCES agentes(id) ON DELETE CASCADE,
           nivel TEXT NOT NULL DEFAULT 'prohibido', crear INTEGER NOT NULL DEFAULT 0);",
    )
}

fn rango(nivel: &str) -> u8 {
    match nivel {
        "controlar" => 2,
        "ver" => 1,
        _ => 0,
    }
}

/// (nivel, puede crear).
fn permiso(c: &rusqlite::Connection, agente: i64) -> (String, bool) {
    c.query_row("SELECT nivel, crear FROM docker_agentes WHERE agente=?1", [agente], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))).unwrap_or_else(|_| ("prohibido".into(), false))
}

/// ¿Va el párrafo de `crewdeck-docker` en sus reglas?
pub fn tiene_docker(e: &Estado, agente: i64) -> bool {
    let (n, crear) = permiso(&e.0.datos.c(), agente);
    rango(&n) > 0 || crear
}

// ---------- Lo que pide el agente ----------

#[derive(Debug, PartialEq)]
enum Orden {
    Lista,
    Estado(String),
    Registros(String, u32),
    Accion(&'static str, String),
    Plantillas(String),
    Crear { app: String, tienda: Option<i64>, equipo: Option<String> },
    /// Los equipos vinculados por SSH donde se puede instalar (§5.35, fase 4).
    Equipos,
    /// Construir e instalar una app desde su código (§5.34, fase 4).
    CrearCodigo { url: String, version: Option<String>, equipo: Option<String> },
}

const ACCIONES: [&str; 3] = ["iniciar", "detener", "reiniciar"];
const USO: &str = "Uso: crewdeck-docker lista | estado|iniciar|detener|reiniciar \"<contenedor>\" | registros \"<contenedor>\" [líneas] | plantillas [texto] | equipos | crear \"<app>\" [--tienda <n>] [--equipo \"<nombre>\"] | crear --codigo \"<enlace>\" [--version <etiqueta>] [--equipo \"<nombre>\"]";

fn leer(args: &[String]) -> Result<Orden, String> {
    let a: Vec<&str> = args.iter().map(|x| x.trim()).collect();
    if a.iter().any(|x| x.len() > 200 || x.contains('\0')) {
        return Err(USO.into());
    }
    let nombre = |i: usize| -> Result<String, String> {
        a.get(i).filter(|x| !x.is_empty() && !x.starts_with('-') && x.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))).map(|x| x.to_string()).ok_or_else(|| USO.to_string())
    };
    let largo = |n: usize| if a.len() == n { Ok(()) } else { Err(USO.to_string()) };
    Ok(match a.first().copied().unwrap_or("") {
        "lista" => {
            largo(1)?;
            Orden::Lista
        }
        "estado" => {
            largo(2)?;
            Orden::Estado(nombre(1)?)
        }
        "registros" => {
            if !(2..=3).contains(&a.len()) {
                return Err(USO.into());
            }
            let n = match a.get(2) {
                Some(x) => x.parse::<u32>().ok().filter(|n| (1..=1000).contains(n)).ok_or("Líneas: un número entre 1 y 1000")?,
                None => 100,
            };
            Orden::Registros(nombre(1)?, n)
        }
        x if ACCIONES.contains(&x) => {
            largo(2)?;
            Orden::Accion(ACCIONES.into_iter().find(|y| *y == x).unwrap_or("reiniciar"), nombre(1)?)
        }
        "plantillas" => Orden::Plantillas(a[1..].join(" ")),
        "equipos" => {
            largo(1)?;
            Orden::Equipos
        }
        "crear" if a.get(1) == Some(&"--codigo") => {
            let url = a.get(2).filter(|x| !x.is_empty() && !x.starts_with('-') && !x.chars().any(|c| c.is_control() || c.is_whitespace())).map(|x| x.to_string()).ok_or_else(|| USO.to_string())?;
            let (mut version, mut equipo) = (None, None);
            let mut i = 3;
            while i < a.len() {
                let valor = a.get(i + 1).filter(|x| !x.is_empty() && !x.starts_with('-') && !x.chars().any(|c| c.is_control())).ok_or_else(|| USO.to_string())?;
                match a[i] {
                    "--version" if version.is_none() => version = Some(valor.to_string()),
                    "--equipo" if equipo.is_none() => equipo = Some(valor.to_string()),
                    _ => return Err(USO.into()),
                }
                i += 2;
            }
            Orden::CrearCodigo { url, version, equipo }
        }
        "crear" => {
            let app = a.get(1).filter(|x| !x.is_empty() && !x.starts_with('-')).map(|x| x.to_string()).ok_or_else(|| USO.to_string())?;
            let (mut tienda, mut equipo) = (None, None);
            let mut i = 2;
            while i < a.len() {
                let valor = a.get(i + 1).filter(|x| !x.is_empty() && !x.starts_with('-') && !x.chars().any(|c| c.is_control())).ok_or_else(|| USO.to_string())?;
                match a[i] {
                    "--tienda" if tienda.is_none() => tienda = Some(valor.parse::<i64>().map_err(|_| "--tienda: el número de la tienda (sale en plantillas)".to_string())?),
                    "--equipo" if equipo.is_none() => equipo = Some(valor.to_string()),
                    _ => return Err(USO.into()),
                }
                i += 2;
            }
            Orden::Crear { app, tienda, equipo }
        }
        _ => return Err(USO.into()),
    })
}

/// El nivel que pide cada orden (crear va por su propio permiso).
fn minimo(o: &Orden) -> u8 {
    match o {
        Orden::Lista | Orden::Estado(_) | Orden::Registros(..) => 1,
        Orden::Accion(..) => 2,
        Orden::Plantillas(_) | Orden::Crear { .. } | Orden::Equipos | Orden::CrearCodigo { .. } => 0,
    }
}

type Fallo = (StatusCode, String);

fn fallo(c: StatusCode, m: impl Into<String>) -> Fallo {
    (c, m.into())
}

fn anotar(e: &Estado, texto: &str, contenedor: &str) {
    crate::bitacora::anotar(e, "agente", texto, json!({ "ruta": "docker", "contenedor": contenedor }));
}

pub(crate) async fn aprobar(e: &Estado, agente: i64, quien: &str, motivo: &str, orden: String, pin: bool) -> Result<String, Fallo> {
    let texto = format!("{quien} quiere: {motivo}{}", if pin { " (se aprueba con el PIN)" } else { "" });
    match crate::peticiones::pedir_aprobacion_clase(e, "docker", agente, quien, None, "Docker de este servidor", motivo, vec![orden], vec![], &texto, pin).await {
        Ok(por) => Ok(por),
        Err("rechazado") => Err(fallo(StatusCode::OK, "Rechazado: no se hizo nada")),
        Err("caducado") => Err(fallo(StatusCode::OK, "Nadie respondió a tiempo: no se hizo nada")),
        Err("sin_turno") => Err(fallo(StatusCode::CONFLICT, "Esto pide aprobación y solo se puede pedir durante un turno en una sala")),
        Err(_) => Err(fallo(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar la petición")),
    }
}

fn puertos_texto(c: &Value) -> String {
    let v: Vec<String> = c["puertos"].as_array().into_iter().flatten().filter_map(|p| Some(format!("{}→{}", p["publico"].as_str()?, p["interno"].as_str()?))).collect();
    if v.is_empty() { "sin puertos".into() } else { v.join(", ") }
}

async fn atender(e: &Estado, agente: i64, o: Orden) -> Result<String, Fallo> {
    if crate::sistema::docker_disponible().is_none() {
        return Err(fallo(StatusCode::SERVICE_UNAVAILABLE, "Este servidor no tiene Docker (o Crewdeck no puede usarlo)"));
    }
    let quien = crate::peticiones::nombre_agente(e, agente);
    let (nivel, crear) = permiso(&e.0.datos.c(), agente);
    let min = minimo(&o);
    if rango(&nivel) < min {
        return Err(fallo(
            StatusCode::FORBIDDEN,
            if min == 1 { "No tienes permiso para usar el Docker de este servidor. Si lo necesitas, pídeselo al usuario en el chat." } else { "Solo puedes mirar (lista, estado y registros). Para iniciar, detener o reiniciar, pídeselo al usuario en el chat." },
        ));
    }
    if matches!(o, Orden::Plantillas(_) | Orden::Crear { .. } | Orden::Equipos | Orden::CrearCodigo { .. }) && !crear {
        return Err(fallo(StatusCode::FORBIDDEN, "No tienes permiso para instalar apps. Si lo necesitas, pídeselo al usuario en el chat."));
    }
    let err = |m: String| fallo(StatusCode::BAD_GATEWAY, m);
    match o {
        Orden::Lista => {
            let l = crate::docker::para_agentes().await.map_err(err)?;
            if l.is_empty() {
                return Ok("No hay contenedores (aparte de los de Crewdeck).".into());
            }
            let mut t: Vec<String> = l.iter().map(|c| format!("{}\t{}\t{}\t{}", c["nombre"].as_str().unwrap_or(""), c["estado"].as_str().unwrap_or("?"), c["imagen"].as_str().unwrap_or(""), puertos_texto(c))).collect();
            t.push(format!("Tu permiso: {nivel}{}", if crear { " · puedes instalar apps de la tienda (con aprobación y PIN)" } else { "" }));
            Ok(t.join("\n"))
        }
        Orden::Estado(n) => {
            let c = crate::docker::de_agente(&n).await.map_err(|m| fallo(StatusCode::NOT_FOUND, m))?;
            let mut t = vec![
                format!("{}: {}{}", c["nombre"].as_str().unwrap_or(""), c["estado"].as_str().unwrap_or("?"), c["salud"].as_str().map(|s| format!(" (salud: {s})")).unwrap_or_default()),
                format!("Imagen: {}", c["imagen"].as_str().unwrap_or("")),
                format!("Puertos: {}", puertos_texto(&c)),
                format!("Reinicios: {} · política: {}", c["reinicios"], c["politica_reinicio"].as_str().unwrap_or("no")),
            ];
            if let Some(p) = c["proyecto"].as_str() {
                t.push(format!("Proyecto: {p}{}", c["servicio"].as_str().map(|s| format!(" (servicio {s})")).unwrap_or_default()));
            }
            if c["estado"] == "exited" {
                t.push(format!("Salió con código {} el {}", c["codigo_salida"], c["terminado"].as_str().unwrap_or("?")));
            }
            Ok(t.join("\n"))
        }
        Orden::Registros(n, lineas) => {
            let c = crate::docker::de_agente(&n).await.map_err(|m| fallo(StatusCode::NOT_FOUND, m))?;
            let id = c["id"].as_str().unwrap_or("").to_string();
            let v = crate::docker::registros_de_agente(&id, lineas).await.map_err(err)?;
            anotar(e, &format!("{quien} leyó los registros de «{n}»"), &n);
            Ok(if v.is_empty() { "(sin registros)".into() } else { v.join("\n") })
        }
        Orden::Accion(accion, n) => {
            let c = crate::docker::de_agente(&n).await.map_err(|m| fallo(StatusCode::NOT_FOUND, m))?;
            if crate::peticiones::turno_de_miembro(e, agente) {
                aprobar(e, agente, &quien, &format!("«{accion}» el contenedor «{n}» (lo pidió un miembro)"), format!("crewdeck-docker {accion} \"{n}\""), false).await?;
            }
            crate::docker::accion_de_agente(c["id"].as_str().unwrap_or(""), accion).await.map_err(|m| fallo(StatusCode::CONFLICT, m))?;
            anotar(e, &format!("{quien} dio la orden «{accion}» al contenedor «{n}»"), &n);
            Ok(format!("Hecho: «{accion}» en «{n}»"))
        }
        Orden::Plantillas(q) => {
            let v = crate::tienda::apps_para_agente(e, &q);
            if v.is_empty() {
                return Ok(if q.trim().is_empty() { "La tienda no tiene apps para este equipo.".into() } else { format!("Ninguna app de la tienda coincide con «{q}».") });
            }
            let mut t: Vec<String> = v
                .iter()
                .take(60)
                .map(|a| {
                    format!(
                        "{}\t{}\ttienda {}{}{}",
                        a["app"].as_str().unwrap_or(""),
                        a["titulo"].as_str().unwrap_or(""),
                        a["tienda"],
                        a["lema"].as_str().map(|l| format!("\t{l}")).unwrap_or_default(),
                        a["instalada"].as_str().map(|p| format!("\t(ya instalada: {p})")).unwrap_or_default()
                    )
                })
                .collect();
            if v.len() > 60 {
                t.push(format!("… y {} más: afina con crewdeck-docker plantillas <texto>", v.len() - 60));
            }
            Ok(t.join("\n"))
        }
        Orden::Equipos => {
            let v = crate::tienda_equipos::equipos_para_agente(e);
            if v.is_empty() {
                return Ok("No hay otros equipos vinculados por SSH: solo se puede instalar en este servidor.".into());
            }
            // Solo el nombre: el agente no necesita saber con qué cuenta ni en qué dirección.
            let mut t: Vec<String> = v.into_iter().map(|(n, _, _)| n).collect();
            t.push("Instala en uno con: crewdeck-docker crear \"<app>\" --equipo \"<nombre>\" (necesita Docker allí y aprobación con PIN)".into());
            Ok(t.join("\n"))
        }
        Orden::CrearCodigo { url, version, equipo } => crate::codigo_agentes::crear(e, agente, &quien, &url, version.as_deref(), equipo.as_deref()).await,
        Orden::Crear { app, tienda, equipo } => {
            let v = crate::tienda::apps_para_agente(e, "");
            let bajo = app.to_lowercase();
            let hallada: Vec<&Value> = v
                .iter()
                .filter(|a| tienda.is_none_or(|t| a["tienda"] == t))
                .filter(|a| a["app"].as_str().is_some_and(|x| x.to_lowercase() == bajo) || a["titulo"].as_str().is_some_and(|x| x.to_lowercase() == bajo))
                .collect();
            let a = match hallada.as_slice() {
                [] => return Err(fallo(StatusCode::NOT_FOUND, format!("No hay ninguna app «{app}» en la tienda. Búscala con: crewdeck-docker plantillas {app}"))),
                [a] => *a,
                _ => return Err(fallo(StatusCode::CONFLICT, format!("Hay «{app}» en varias tiendas: di cuál con --tienda <n> (sale en plantillas)"))),
            };
            let (tid, nombre_app) = (a["tienda"].as_i64().unwrap_or(0), a["app"].as_str().unwrap_or("").to_string());
            let titulo = a["titulo"].as_str().unwrap_or(&nombre_app).to_string();
            if let Some(eq) = equipo {
                let prep = crate::tienda_equipos::preparar_para_agente(e, &eq, tid, &nombre_app).await.map_err(|m| fallo(StatusCode::CONFLICT, m))?;
                let motivo = format!("instalar la app «{titulo}» de la tienda en el equipo {} (proyecto «{}», datos en {}; allí no hay portero que lo revise)", prep.equipo_nombre, prep.nombre, prep.base);
                let por = aprobar(e, agente, &quien, &motivo, format!("crewdeck-docker crear \"{nombre_app}\" --tienda {tid} --equipo \"{}\"", prep.equipo_nombre), true).await?;
                let (eqn, proyecto) = (prep.equipo_nombre.clone(), prep.nombre.clone());
                let salida = crate::tienda_equipos::instalar_de_agente(e, tid, &nombre_app, prep, &format!("{quien} (aprobado por {por})")).await.map_err(err)?;
                anotar(e, &format!("{quien} instaló la app «{titulo}» de la tienda en {eqn} (aprobado por {por})"), &proyecto);
                let s: String = salida.lines().rev().take(5).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
                return Ok(format!("Instalada «{titulo}» en {eqn} como proyecto «{proyecto}» (aprobado por {por}).{}", if s.trim().is_empty() { String::new() } else { format!("\n{s}") }));
            }
            let (proyecto, compose, base) = crate::tienda::preparar_para_agente(e, tid, &nombre_app).await.map_err(|m| fallo(StatusCode::CONFLICT, m))?;
            let motivo = format!("instalar la app «{titulo}» de la tienda (proyecto «{proyecto}», datos en {base})");
            let por = aprobar(e, agente, &quien, &motivo, format!("crewdeck-docker crear \"{nombre_app}\" --tienda {tid}"), true).await?;
            let salida = crate::tienda::instalar_de_agente(e, tid, &nombre_app, &proyecto, compose, &base).await.map_err(err)?;
            anotar(e, &format!("{quien} instaló la app «{titulo}» de la tienda (aprobado por {por})"), &proyecto);
            let s: String = salida.lines().rev().take(5).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
            Ok(format!("Instalada «{titulo}» como proyecto «{proyecto}» (aprobado por {por}). Mírala con: crewdeck-docker lista{}", if s.trim().is_empty() { String::new() } else { format!("\n{s}") }))
        }
    }
}

#[derive(Deserialize)]
struct Pedido {
    #[serde(default)]
    args: Vec<String>,
}

async fn orden(State((e, agente)): State<Agente>, Json(p): Json<Pedido>) -> (StatusCode, Json<Value>) {
    let o = match leer(&p.args) {
        Ok(o) => o,
        Err(m) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))),
    };
    match atender(&e, agente, o).await {
        Ok(t) => (StatusCode::OK, Json(json!({ "ok": true, "texto": t }))),
        Err((StatusCode::OK, m)) => (StatusCode::OK, Json(json!({ "error": m, "estado": if m.starts_with("Rechazado") { "rechazado" } else { "caducado" } }))),
        Err((c, m)) => (c, Json(json!({ "error": m }))),
    }
}

/// Las rutas del socket de cada agente (las une `peticiones::escuchar`).
pub(crate) fn rutas() -> Router<Agente> {
    Router::new().route("/docker", post(orden))
}

// ---------- Administradores ----------

pub async fn agente_ver(State(e): State<Estado>, h: HeaderMap, Path(agente): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    crate::api::fila(&e, agente)?;
    let (nivel, crear) = permiso(&e.0.datos.c(), agente);
    Ok(Json(json!({ "nivel": nivel, "crear": crear, "niveles": NIVELES })))
}

#[derive(Deserialize)]
pub struct Cambio {
    nivel: String,
    crear: bool,
}

pub async fn agente_cambiar(State(e): State<Estado>, h: HeaderMap, Path(agente): Path<i64>, Json(p): Json<Cambio>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let f = crate::api::fila(&e, agente)?;
    if crate::ia_local::es_local(&f.tipo) {
        return Err(error(StatusCode::BAD_REQUEST, "La IA local no usa herramientas de Crewdeck"));
    }
    if !NIVELES.contains(&p.nivel.as_str()) {
        return Err(error(StatusCode::BAD_REQUEST, "Nivel no válido (prohibido, ver o controlar)"));
    }
    e.0.datos
        .c()
        .execute("INSERT INTO docker_agentes (agente, nivel, crear) VALUES (?1, ?2, ?3) ON CONFLICT(agente) DO UPDATE SET nivel=excluded.nivel, crear=excluded.crear", params![agente, p.nivel, p.crear])
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    let que = match p.nivel.as_str() {
        "ver" => "puede ver el Docker de este servidor",
        "controlar" => "puede ver y controlar (iniciar, detener, reiniciar) el Docker de este servidor",
        _ => "no puede usar el Docker de este servidor",
    };
    let crear = if p.crear { " y puede instalar apps de la tienda (con aprobación y PIN)" } else { "" };
    crate::bitacora::anotar(&e, "sistema", &format!("{}: {} {que}{crear}", yo.usuario, f.nombre), json!({ "ruta": "docker", "agente": agente }));
    crate::api::refrescar_reglas(&e, &[agente]).await;
    Ok(Json(json!({ "agente": agente, "nivel": p.nivel, "crear": p.crear })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn a(x: &[&str]) -> Vec<String> {
        x.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn lee_las_ordenes() {
        assert_eq!(leer(&a(&["lista"])).unwrap(), Orden::Lista);
        assert_eq!(leer(&a(&["estado", " jellyfin "])).unwrap(), Orden::Estado("jellyfin".into()));
        assert_eq!(leer(&a(&["registros", "web-app-1"])).unwrap(), Orden::Registros("web-app-1".into(), 100));
        assert_eq!(leer(&a(&["registros", "x", "500"])).unwrap(), Orden::Registros("x".into(), 500));
        assert_eq!(leer(&a(&["reiniciar", "x"])).unwrap(), Orden::Accion("reiniciar", "x".into()));
        assert_eq!(leer(&a(&["plantillas", "media", "server"])).unwrap(), Orden::Plantillas("media server".into()));
        assert_eq!(leer(&a(&["plantillas"])).unwrap(), Orden::Plantillas(String::new()));
        assert_eq!(leer(&a(&["crear", "Jellyfin"])).unwrap(), Orden::Crear { app: "Jellyfin".into(), tienda: None, equipo: None });
        assert_eq!(leer(&a(&["crear", "--codigo", "https://github.com/a/b"])).unwrap(), Orden::CrearCodigo { url: "https://github.com/a/b".into(), version: None, equipo: None });
        assert_eq!(leer(&a(&["crear", "--codigo", "https://github.com/a/b", "--equipo", "pc de Ana", "--version", "v1.2"])).unwrap(), Orden::CrearCodigo { url: "https://github.com/a/b".into(), version: Some("v1.2".into()), equipo: Some("pc de Ana".into()) });
        assert!(leer(&a(&["crear", "--codigo"])).is_err());
        assert!(leer(&a(&["crear", "--codigo", "https://github.com/a/b c"])).is_err());
        assert!(leer(&a(&["crear", "--codigo", "https://github.com/a/b", "--tienda", "2"])).is_err());
        assert_eq!(leer(&a(&["crear", "Jellyfin", "--tienda", "2"])).unwrap(), Orden::Crear { app: "Jellyfin".into(), tienda: Some(2), equipo: None });
        assert_eq!(leer(&a(&["crear", "Jellyfin", "--equipo", "pc de Ana", "--tienda", "2"])).unwrap(), Orden::Crear { app: "Jellyfin".into(), tienda: Some(2), equipo: Some("pc de Ana".into()) });
        assert_eq!(leer(&a(&["equipos"])).unwrap(), Orden::Equipos);
        for malo in [vec!["crear", "x", "--equipo"], vec!["crear", "x", "--equipo", "a", "--equipo", "b"], vec!["crear", "x", "--equipo", "-a"], vec!["crear", "x", "--equipo", "a\nb"], vec!["equipos", "x"], vec!["crear", "x", "--otro", "y"]] {
            assert!(leer(&a(&malo)).is_err(), "{malo:?}");
        }
        for mal in [
            vec![], vec!["rm"], vec!["lista", "x"], vec!["estado"], vec!["estado", "-f"], vec!["estado", "a b"], vec!["estado", "a;b"], vec!["detener", "x", "y"],
            vec!["registros", "x", "0"], vec!["registros", "x", "9999"], vec!["registros", "x", "-1"], vec!["crear"], vec!["crear", "--tienda", "1"],
            vec!["crear", "x", "--tienda"], vec!["crear", "x", "--tienda", "uno"], vec!["crear", "x", "y"], vec!["exec", "x", "sh"], vec!["estado", "a\0b"],
        ] {
            assert!(leer(&a(&mal)).is_err(), "{mal:?}");
        }
        assert!(leer(&a(&["estado", &"x".repeat(201)])).is_err());
    }

    #[test]
    fn niveles() {
        assert!(rango("prohibido") < rango("ver") && rango("ver") < rango("controlar"));
        assert_eq!(rango("otro"), 0);
        assert_eq!(minimo(&Orden::Lista), 1);
        assert_eq!(minimo(&Orden::Registros("x".into(), 1)), 1);
        for x in ACCIONES {
            assert_eq!(minimo(&Orden::Accion(x, "c".into())), 2);
        }
        assert_eq!(minimo(&Orden::Crear { app: "x".into(), tienda: None, equipo: None }), 0, "crear va por su propio permiso");
    }

    #[test]
    fn tabla() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch("PRAGMA foreign_keys=ON; CREATE TABLE agentes (id INTEGER PRIMARY KEY, nombre TEXT);").unwrap();
        crear_tablas(&c).unwrap();
        crear_tablas(&c).unwrap();
        c.execute("INSERT INTO agentes VALUES (1,'eco')", []).unwrap();
        assert_eq!(permiso(&c, 1), ("prohibido".into(), false), "por defecto nada");
        c.execute("INSERT INTO docker_agentes VALUES (1,'ver',1)", []).unwrap();
        assert_eq!(permiso(&c, 1), ("ver".into(), true));
        c.execute("DELETE FROM agentes WHERE id=1", []).unwrap();
        assert_eq!(permiso(&c, 1), ("prohibido".into(), false));
    }
}
