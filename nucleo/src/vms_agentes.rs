//! Máquinas virtuales, V5 (Plan de la fase 6, con el cambio de Axel del 2026-12-21, DISENO §5.25): los agentes y
//! las VMs.
//!
//! - **Nivel por agente y VM** (`vm_permisos`): `prohibido` (por defecto: ni la ve), `ver` (lista, estado y
//!   captura) y `controlar` (además encender, apagar, forzar, reiniciar, pausar, seguir, guardar una instantánea y
//!   volver a una; volver pide aprobación en la sala, salvo en las VMs marcadas «de pruebas»).
//! - **Permiso `crear` por agente** (`vm_agentes`): crear VMs nuevas, que quedan con `controlar` para él y con él
//!   como creador (`vm_marcas.creador`), y borrar solo las que creó él. Cada creación y cada borrado se aprueban en la
//!   sala con el **PIN de aprobaciones** (también en el panel; en Telegram y en Crewdeck Chat se pide siempre).
//!
//! El agente usa `crewdeck-vm` por su socket (como `crewdeck-ssh`) y nombra las VMs por su nombre. Todo lo que hace
//! pasa por las mismas acciones del ayudante que usa el panel, que vuelve a comprobar la marca de Crewdeck.
//! La captura de pantalla (`vm_captura`) la hace el ayudante con `virsh screenshot` y la deja en
//! `<datos>/vms-capturas/`; el núcleo la lee, la borra y se la pasa al agente en base64.

use crate::api::{admin, error, Estado, R};
use crate::peticiones::Agente;
use crate::vms::{propia, uuid_valido, virsh, IMAGENES};
use crate::vms_crear::{nombre_iso_valido, nombre_valido};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path as Ruta, PathBuf};

pub const NIVELES: [&str; 3] = ["prohibido", "ver", "controlar"];

/// El programa que usa el agente (Node, como `crewdeck-ssh`).
pub const CLIENTE: &str = r#"#!/usr/bin/env node
// crewdeck-vm: usa las máquinas virtuales de Crewdeck que tienes asignadas (o las que creaste).
const http = require('http'), fs = require('fs');
let a = process.argv.slice(2);
function uso() {
  console.error([
    'Uso: crewdeck-vm lista',
    '     crewdeck-vm estado|encender|apagar|forzar|reiniciar|pausar|seguir "<VM>"',
    '     crewdeck-vm captura "<VM>" [--salida <archivo.png>]',
    '     crewdeck-vm instantanea "<VM>" "<nombre>"',
    '     crewdeck-vm volver "<VM>" "<instantánea>"',
    '     crewdeck-vm crear "<nombre>" <cpu> <ram_mb> <disco_gb> [<iso>|<plantilla>]',
    '     crewdeck-vm borrar "<VM>"',
  ].join('\n'));
  process.exit(2);
}
let salida = '';
const i = a.indexOf('--salida');
if (i >= 0) { salida = a[i + 1] || ''; if (!salida) uso(); a.splice(i, 2); }
if (!a.length) uso();
if (['crear', 'borrar', 'volver'].includes(a[0])) console.error('Pidiendo a Crewdeck… (si hace falta aprobación, espera a que respondan en el chat)');
const d = JSON.stringify({ args: a });
const r = http.request({ socketPath: '/run/crewdeck/nucleo.sock', path: '/vm', method: 'POST',
  headers: { 'content-type': 'application/json', 'content-length': Buffer.byteLength(d) } }, (res) => {
  const partes = [];
  res.on('data', (c) => partes.push(c));
  res.on('end', () => {
    let v;
    try { v = JSON.parse(Buffer.concat(partes).toString()); } catch { v = { error: 'HTTP ' + res.statusCode }; }
    if (v.uso) uso();
    if (v.error) { console.error(v.error); process.exit(1); }
    if (v.captura) {
      const f = salida || `captura-${new Date().toISOString().replace(/[:.]/g, '-')}.png`;
      fs.writeFileSync(f, Buffer.from(v.captura, 'base64'));
      console.log(`${v.texto}\nGuardada en ${f}`);
      return;
    }
    console.log(v.texto);
  });
});
r.on('error', (e) => { console.error('No se pudo hablar con Crewdeck: ' + e.message); process.exit(1); });
r.write(d);
r.end();
"#;

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch("CREATE TABLE IF NOT EXISTS vm_agentes (agente INTEGER PRIMARY KEY REFERENCES agentes(id) ON DELETE CASCADE, crear INTEGER NOT NULL DEFAULT 0);")?;
    // En bases de antes falla si ya existe, y no pasa nada.
    let _ = c.execute("ALTER TABLE vm_marcas ADD COLUMN creador INTEGER REFERENCES agentes(id) ON DELETE SET NULL", []);
    // Los niveles del primer plan (pedir/permitido) no llegaron a usarse; por si acaso, pasan a los nuevos.
    let _ = c.execute("UPDATE vm_permisos SET nivel='controlar' WHERE nivel IN ('pedir','permitido')", []);
    Ok(())
}

fn rango(nivel: &str) -> u8 {
    match nivel {
        "controlar" => 2,
        "ver" => 1,
        _ => 0,
    }
}

fn nivel(c: &rusqlite::Connection, agente: i64, vm: &str) -> String {
    c.query_row("SELECT nivel FROM vm_permisos WHERE agente=?1 AND vm=?2", params![agente, vm], |r| r.get(0)).unwrap_or_else(|_| "prohibido".into())
}

fn puede_crear(c: &rusqlite::Connection, agente: i64) -> bool {
    c.query_row("SELECT crear FROM vm_agentes WHERE agente=?1", [agente], |r| r.get::<_, bool>(0)).unwrap_or(false)
}

/// (de pruebas, creador).
fn marca(c: &rusqlite::Connection, vm: &str) -> (bool, Option<i64>) {
    c.query_row("SELECT de_pruebas, creador FROM vm_marcas WHERE vm=?1", [vm], |r| Ok((r.get::<_, bool>(0)?, r.get::<_, Option<i64>>(1)?))).optional().ok().flatten().unwrap_or((false, None))
}

/// ¿Va el párrafo de `crewdeck-vm` en sus reglas?
pub fn tiene_vms(e: &Estado, agente: i64) -> bool {
    let c = e.0.datos.c();
    puede_crear(&c, agente) || c.query_row("SELECT 1 FROM vm_permisos WHERE agente=?1 AND nivel<>'prohibido' LIMIT 1", [agente], |_| Ok(())).is_ok()
}

// ---------- Lo que pide el agente ----------

#[derive(Debug, PartialEq)]
enum Orden {
    Lista,
    Estado(String),
    /// encender, apagar, forzar, reiniciar, pausar o seguir.
    Accion(&'static str, String),
    Captura(String),
    Instantanea(String, String),
    Volver(String, String),
    Crear { nombre: String, cpu: u32, ram_mb: u64, disco_gb: u64, origen: Option<String> },
    Borrar(String),
}

const ACCIONES: [&str; 6] = ["encender", "apagar", "forzar", "reiniciar", "pausar", "seguir"];
const USO: &str = "Uso: crewdeck-vm lista | estado|encender|apagar|forzar|reiniciar|pausar|seguir|captura|borrar \"<VM>\" | instantanea \"<VM>\" \"<nombre>\" | volver \"<VM>\" \"<instantánea>\" | crear \"<nombre>\" <cpu> <ram_mb> <disco_gb> [<iso>|<plantilla>]";

/// Lee los argumentos de `crewdeck-vm` (sin `--salida`, que se queda en el cliente).
fn leer(args: &[String]) -> Result<Orden, String> {
    let a: Vec<&str> = args.iter().map(|x| x.trim()).collect();
    if a.iter().any(|x| x.len() > 200 || x.contains('\0')) {
        return Err(USO.into());
    }
    let vm = |i: usize| -> Result<String, String> { a.get(i).filter(|x| !x.is_empty()).map(|x| x.to_string()).ok_or_else(|| USO.to_string()) };
    let num = |i: usize, que: &str| -> Result<u64, String> { a.get(i).and_then(|x| x.parse::<u64>().ok()).filter(|n| *n > 0).ok_or_else(|| format!("{que}: un número entero mayor que 0")) };
    let largo = |n: usize| if a.len() == n { Ok(()) } else { Err(USO.to_string()) };
    Ok(match a.first().copied().unwrap_or("") {
        "lista" => {
            largo(1)?;
            Orden::Lista
        }
        "estado" => {
            largo(2)?;
            Orden::Estado(vm(1)?)
        }
        "captura" => {
            largo(2)?;
            Orden::Captura(vm(1)?)
        }
        "borrar" => {
            largo(2)?;
            Orden::Borrar(vm(1)?)
        }
        x if ACCIONES.contains(&x) => {
            largo(2)?;
            Orden::Accion(ACCIONES.into_iter().find(|y| *y == x).unwrap_or("encender"), vm(1)?)
        }
        "instantanea" | "instantánea" => {
            largo(3)?;
            let n = vm(2)?;
            if !nombre_valido(&n) {
                return Err("Nombre de la instantánea no válido: hasta 40 letras, números, espacios, - _ .".into());
            }
            Orden::Instantanea(vm(1)?, n)
        }
        "volver" => {
            largo(3)?;
            Orden::Volver(vm(1)?, vm(2)?)
        }
        "crear" => {
            if !(5..=6).contains(&a.len()) {
                return Err(USO.into());
            }
            let nombre = vm(1)?;
            if !nombre_valido(&nombre) {
                return Err("Nombre no válido: hasta 40 letras, números, espacios, - _ .".into());
            }
            let cpu = num(2, "CPU")?;
            let (ram_mb, disco_gb) = (num(3, "RAM en MB")?, num(4, "Disco en GB")?);
            if cpu > 256 || ram_mb < 128 {
                return Err(if cpu > 256 { "CPU: demasiadas".into() } else { "RAM: al menos 128 MB".into() });
            }
            let origen = a.get(5).filter(|x| !x.is_empty()).map(|x| x.to_string());
            if let Some(o) = &origen {
                let iso = o.to_ascii_lowercase().ends_with(".iso");
                if (iso && !nombre_iso_valido(o)) || (!iso && !nombre_valido(o)) {
                    return Err("El origen es el nombre de un ISO (acabado en .iso) o de una plantilla".into());
                }
            }
            Orden::Crear { nombre, cpu: cpu as u32, ram_mb, disco_gb, origen }
        }
        _ => return Err(USO.into()),
    })
}

/// El nivel que pide cada orden (crear y borrar van por el permiso `crear`).
fn minimo(o: &Orden) -> u8 {
    match o {
        Orden::Lista | Orden::Estado(_) | Orden::Captura(_) => 1,
        Orden::Accion(..) | Orden::Instantanea(..) | Orden::Volver(..) => 2,
        Orden::Crear { .. } | Orden::Borrar(_) => 0,
    }
}

type Fallo = (StatusCode, String);
type Respuesta = (StatusCode, Json<Value>);

fn fallo(c: StatusCode, m: impl Into<String>) -> Fallo {
    (c, m.into())
}

async fn pedir(accion: &str, args: Value, segundos: u64) -> Result<Value, Fallo> {
    crate::vms::pedir(accion, args, segundos).await.map_err(|x| (x.0, x.1))
}

/// Una VM tal como la ve el agente.
struct Vista {
    vm: Value,
    id: String,
    nombre: String,
    nivel: String,
    de_pruebas: bool,
    suya: bool,
}

/// Todas las VMs, con el nivel del agente en cada una.
async fn todas(e: &Estado, agente: i64) -> Result<Vec<Vista>, Fallo> {
    let v = pedir("vm_lista", json!({}), 60).await?;
    let c = e.0.datos.c();
    Ok(v["vms"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|x| {
            let id = x["id"].as_str().unwrap_or("").to_string();
            let (de_pruebas, creador) = marca(&c, &id);
            Vista { nombre: x["nombre"].as_str().unwrap_or("").to_string(), nivel: nivel(&c, agente, &id), de_pruebas, suya: creador == Some(agente), id, vm: x.clone() }
        })
        .collect())
}

/// La VM por su nombre, si el agente la ve y le basta su nivel. Sin «ver» es como si no existiera.
async fn buscar(e: &Estado, agente: i64, nombre: &str, minimo: u8) -> Result<Vista, Fallo> {
    let v = todas(e, agente).await?.into_iter().find(|x| x.nombre == nombre && rango(&x.nivel) >= 1);
    let v = v.ok_or_else(|| fallo(StatusCode::NOT_FOUND, format!("No tienes ninguna máquina virtual «{nombre}». Mira las tuyas con: crewdeck-vm lista")))?;
    if rango(&v.nivel) < minimo {
        return Err(fallo(StatusCode::FORBIDDEN, format!("En «{nombre}» solo puedes mirar (lista, estado y captura). Si necesitas más, pídeselo al usuario en el chat.")));
    }
    Ok(v)
}

fn gb(b: u64) -> String {
    format!("{:.1} GB", b as f64 / (1u64 << 30) as f64)
}

fn anotar(e: &Estado, texto: &str, vm: &str) {
    crate::bitacora::anotar(e, "agente", texto, json!({ "ruta": "vms", "vm": vm }));
}

/// Aprobación en la sala del turno; con `pin`, aprobar exige el PIN de aprobaciones. Ok(quién aprobó).
async fn aprobar(e: &Estado, agente: i64, quien: &str, vm: &str, motivo: &str, orden: String, pin: bool) -> Result<String, Fallo> {
    let texto = format!("{quien} quiere: {motivo}{}", if pin { " (se aprueba con el PIN)" } else { "" });
    match crate::peticiones::pedir_aprobacion_con(e, agente, quien, None, &format!("VM «{vm}»"), motivo, vec![orden], vec![], &texto, pin).await {
        Ok(por) => Ok(por),
        Err("rechazado") => Err(fallo(StatusCode::OK, "Rechazado: no se hizo nada")),
        Err("caducado") => Err(fallo(StatusCode::OK, "Nadie respondió a tiempo: no se hizo nada")),
        Err("sin_turno") => Err(fallo(StatusCode::CONFLICT, "Esto pide aprobación y solo se puede pedir durante un turno en una sala")),
        Err(_) => Err(fallo(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar la petición")),
    }
}

/// Instantáneas que puede tener una VM para que un agente haga otra.
const MAX_INSTANTANEAS_AGENTE: usize = 10;
/// GB libres que deben quedar donde van los discos para que un agente haga una instantánea.
const MIN_LIBRE_GB_INSTANTANEA: u64 = 10;

/// Si el turno lo pidió un miembro (no admin), lo que cambia algo pasa por aprobación (auditoría 2026-12).
async fn si_miembro(e: &Estado, agente: i64, quien: &str, vm: &str, motivo: &str, orden: String) -> Result<(), Fallo> {
    if crate::peticiones::turno_de_miembro(e, agente) {
        aprobar(e, agente, quien, vm, &format!("{motivo} (lo pidió un miembro)"), orden, false).await?;
    }
    Ok(())
}

fn hecho(texto: String) -> Result<Value, Fallo> {
    Ok(json!({ "ok": true, "texto": texto }))
}

async fn atender(e: &Estado, agente: i64, o: Orden) -> Result<Value, Fallo> {
    let quien = crate::peticiones::nombre_agente(e, agente);
    let min = minimo(&o);
    match o {
        Orden::Lista => {
            let l: Vec<Vista> = todas(e, agente).await?.into_iter().filter(|x| rango(&x.nivel) >= 1).collect();
            let crear = puede_crear(&e.0.datos.c(), agente);
            let mut t: Vec<String> = l
                .iter()
                .map(|x| {
                    let mut s = format!("{}\t{}\t{}", x.nombre, x.vm["estado"].as_str().unwrap_or("?"), x.nivel);
                    if x.de_pruebas {
                        s.push_str("\tde pruebas");
                    }
                    if x.suya {
                        s.push_str("\tcreada por ti");
                    }
                    if let Some(ip) = x.vm["ip"].as_str() {
                        s.push_str(&format!("\t{ip}"));
                    }
                    s
                })
                .collect();
            if t.is_empty() {
                t.push("No tienes ninguna máquina virtual asignada.".into());
            }
            t.push(if crear { "Puedes crear máquinas nuevas (con aprobación y PIN).".into() } else { "No puedes crear máquinas nuevas.".into() });
            let vms: Vec<Value> = l.iter().map(|x| json!({ "nombre": x.nombre, "estado": x.vm["estado"], "nivel": x.nivel, "de_pruebas": x.de_pruebas, "tuya": x.suya, "ip": x.vm["ip"] })).collect();
            Ok(json!({ "ok": true, "texto": t.join("\n"), "vms": vms, "crear": crear }))
        }
        Orden::Estado(n) => {
            let v = buscar(e, agente, &n, min).await?;
            let x = &v.vm;
            let mut t = vec![
                format!("{}: {}", v.nombre, x["estado"].as_str().unwrap_or("?")),
                format!("Sistema: {} · {} CPU · {} de RAM", x["sistema"].as_str().unwrap_or("otro"), x["cpu"], gb(x["ram"].as_u64().unwrap_or(0))),
            ];
            for d in x["discos"].as_array().into_iter().flatten() {
                t.push(format!("Disco {}: {} (ocupa {})", d["nombre"].as_str().unwrap_or(""), gb(d["tamano"].as_u64().unwrap_or(0)), gb(d["ocupa"].as_u64().unwrap_or(0))));
            }
            t.push(format!("IP: {}", x["ip"].as_str().unwrap_or("sin IP (o apagada)")));
            t.push(format!("Tu permiso: {}{}{}", v.nivel, if v.de_pruebas { " · de pruebas" } else { "" }, if v.suya { " · creada por ti" } else { "" }));
            if x["de_fuera"] == true {
                t.push("Creada fuera de Crewdeck: solo se mira.".into());
            } else {
                let l = pedir("vm_instantanea_lista", json!({ "id": v.id }), 60).await.unwrap_or(json!([]));
                let n: Vec<String> = l.as_array().into_iter().flatten().filter_map(|i| i["nombre"].as_str().map(|s| format!("«{s}»"))).collect();
                t.push(format!("Instantáneas: {}", if n.is_empty() { "ninguna".into() } else { n.join(", ") }));
            }
            Ok(json!({ "ok": true, "texto": t.join("\n"), "vm": x }))
        }
        Orden::Accion(accion, n) => {
            let v = buscar(e, agente, &n, min).await?;
            si_miembro(e, agente, &quien, &n, &format!("«{accion}» en la máquina virtual «{n}»"), format!("crewdeck-vm {accion} \"{n}\"")).await?;
            pedir(&format!("vm_{accion}"), json!({ "id": v.id }), 90).await?;
            if accion == "apagar" {
                crate::vms::marcar_apagando(&v.id);
            }
            crate::vms::despertador().notify_one();
            anotar(e, &format!("{quien} dio la orden «{accion}» a la máquina virtual «{n}»"), &v.id);
            hecho(format!("Hecho: «{accion}» en «{n}»{}", if accion == "apagar" { " (el sistema de la máquina tarda un poco en cerrarse)" } else { "" }))
        }
        Orden::Captura(n) => {
            let v = buscar(e, agente, &n, min).await?;
            let png = captura(e, &v.id).await?;
            anotar(e, &format!("{quien} sacó una captura de la pantalla de la máquina virtual «{n}»"), &v.id);
            Ok(json!({ "ok": true, "texto": format!("Captura de «{n}» ({} KB)", png.len().div_ceil(1024)), "captura": base64::engine::general_purpose::STANDARD.encode(&png) }))
        }
        Orden::Instantanea(n, nombre) => {
            let v = buscar(e, agente, &n, min).await?;
            // Tope por VM y espacio libre: un agente no llena el disco del servidor a base de instantáneas.
            let l = pedir("vm_instantanea_lista", json!({ "id": v.id }), 60).await?;
            if l.as_array().map_or(0, |a| a.len()) >= MAX_INSTANTANEAS_AGENTE {
                return Err(fallo(StatusCode::CONFLICT, format!("«{n}» ya tiene {MAX_INSTANTANEAS_AGENTE} instantáneas o más: pide al usuario que borre alguna")));
            }
            let libre = tokio::task::spawn_blocking(|| crate::vms_crear::limites().2).await.unwrap_or(0);
            if libre < MIN_LIBRE_GB_INSTANTANEA {
                return Err(fallo(StatusCode::INSUFFICIENT_STORAGE, format!("Quedan {libre} GB libres donde van los discos de las VMs: no hago más instantáneas")));
            }
            si_miembro(e, agente, &quien, &n, &format!("hacer la instantánea «{nombre}» de la máquina virtual «{n}»"), format!("crewdeck-vm instantanea \"{n}\" \"{nombre}\"")).await?;
            pedir("vm_instantanea_crear", json!({ "id": v.id, "nombre": nombre }), 1800).await?;
            anotar(e, &format!("{quien} hizo la instantánea «{nombre}» de la máquina virtual «{n}»"), &v.id);
            hecho(format!("Hecha la instantánea «{nombre}» de «{n}»"))
        }
        Orden::Volver(n, inst) => {
            let v = buscar(e, agente, &n, min).await?;
            if v.vm["estado"] != "apagada" {
                return Err(fallo(StatusCode::CONFLICT, "Apágala primero: las instantáneas se usan con la máquina apagada"));
            }
            let l = pedir("vm_instantanea_lista", json!({ "id": v.id }), 60).await?;
            // Por nombre (la más nueva si se repite) o por su id.
            let iid = l.as_array().into_iter().flatten().rev().find(|i| i["nombre"] == inst.as_str() || i["id"] == inst.as_str()).and_then(|i| i["id"].as_str()).map(String::from);
            let iid = iid.ok_or_else(|| fallo(StatusCode::NOT_FOUND, format!("«{n}» no tiene ninguna instantánea «{inst}». Mira cuáles tiene con: crewdeck-vm estado \"{n}\"")))?;
            let como = if v.de_pruebas && !crate::peticiones::turno_de_miembro(e, agente) {
                "sin aprobación: es de pruebas".to_string()
            } else {
                let por = aprobar(e, agente, &quien, &n, &format!("volver la máquina virtual «{n}» a la instantánea «{inst}» (se pierde lo posterior)"), format!("crewdeck-vm volver \"{n}\" \"{inst}\""), false).await?;
                format!("aprobado por {por}")
            };
            // Como la casilla de la web, pero siempre: lo de ahora queda guardado por si el agente se equivocó.
            pedir("vm_instantanea_crear", json!({ "id": v.id, "nombre": "Antes de volver - agente" }), 1800).await?;
            pedir("vm_instantanea_volver", json!({ "id": v.id, "instantanea": iid }), 1800).await?;
            crate::vms::despertador().notify_one();
            anotar(e, &format!("{quien} volvió la máquina virtual «{n}» a la instantánea «{inst}» ({como})"), &v.id);
            hecho(format!("Hecho: «{n}» volvió a «{inst}» ({como}). Lo de antes quedó en la instantánea «Antes de volver - agente»."))
        }
        Orden::Crear { nombre, cpu, ram_mb, disco_gb, origen } => crear(e, agente, &quien, nombre, cpu, ram_mb, disco_gb, origen).await,
        Orden::Borrar(n) => {
            if !puede_crear(&e.0.datos.c(), agente) {
                return Err(fallo(StatusCode::FORBIDDEN, "No tienes permiso para crear ni borrar máquinas virtuales. Si lo necesitas, pídeselo al usuario en el chat."));
            }
            let v = todas(e, agente).await?.into_iter().find(|x| x.nombre == n && x.suya);
            let v = v.ok_or_else(|| fallo(StatusCode::NOT_FOUND, format!("No creaste ninguna máquina «{n}»: solo puedes borrar las tuyas")))?;
            if v.vm["estado"] != "apagada" {
                return Err(fallo(StatusCode::CONFLICT, "Apágala primero (crewdeck-vm apagar o forzar)"));
            }
            let por = aprobar(e, agente, &quien, &n, &format!("borrar la máquina virtual «{n}» con sus discos e instantáneas"), format!("crewdeck-vm borrar \"{n}\""), true).await?;
            pedir("vm_borrar", json!({ "id": v.id, "nombre": n }), 120).await?;
            {
                let c = e.0.datos.c();
                let _ = c.execute("DELETE FROM vm_permisos WHERE vm=?1", [&v.id]);
                let _ = c.execute("DELETE FROM vm_marcas WHERE vm=?1", [&v.id]);
            }
            crate::vms::despertador().notify_one();
            anotar(e, &format!("{quien} borró la máquina virtual «{n}» y sus discos (aprobado por {por})"), &v.id);
            hecho(format!("Borrada «{n}» con sus discos (aprobado por {por})"))
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn crear(e: &Estado, agente: i64, quien: &str, nombre: String, cpu: u32, ram_mb: u64, disco_gb: u64, origen: Option<String>) -> Result<Value, Fallo> {
    if !puede_crear(&e.0.datos.c(), agente) {
        return Err(fallo(StatusCode::FORBIDDEN, "No tienes permiso para crear máquinas virtuales. Si lo necesitas, pídeselo al usuario en el chat."));
    }
    // Lo que se puede saber antes de molestar al usuario con la aprobación.
    crate::vms_crear::comprobar_recursos(cpu, ram_mb, None, crate::vms_crear::limites()).map_err(|m| fallo(StatusCode::BAD_REQUEST, m))?;
    let v = pedir("vm_lista", json!({}), 60).await?;
    if v["vms"].as_array().into_iter().flatten().any(|x| x["nombre"] == nombre.as_str()) {
        return Err(fallo(StatusCode::CONFLICT, "Ya hay una máquina con ese nombre"));
    }
    let (mut iso, mut plantilla, mut sistema) = (None, None, "linux".to_string());
    match &origen {
        Some(o) if o.to_ascii_lowercase().ends_with(".iso") => {
            let l = pedir("vm_isos", json!({}), 30).await?;
            if !l.as_array().into_iter().flatten().any(|i| i["nombre"] == o.as_str() || i["id"] == o.as_str()) {
                return Err(fallo(StatusCode::NOT_FOUND, format!("No hay ningún ISO «{o}» en el servidor")));
            }
            iso = Some(o.clone());
        }
        Some(o) => {
            let l = pedir("vm_plantillas", json!({}), 30).await?;
            let p = l.as_array().into_iter().flatten().find(|p| p["nombre"] == o.as_str()).ok_or_else(|| fallo(StatusCode::NOT_FOUND, format!("No hay ninguna plantilla «{o}»")))?;
            plantilla = p["id"].as_str().map(String::from);
            sistema = p["sistema"].as_str().unwrap_or("linux").to_string();
        }
        None => {}
    }
    let de = origen.as_ref().map(|o| format!(", desde «{o}»")).unwrap_or_else(|| ", sin sistema".into());
    let motivo = format!("crear la máquina virtual «{nombre}» ({cpu} CPU, {ram_mb} MB, {disco_gb} GB{de})");
    let orden = format!("crewdeck-vm crear \"{nombre}\" {cpu} {ram_mb} {disco_gb}{}", origen.as_ref().map(|o| format!(" \"{o}\"")).unwrap_or_default());
    let por = aprobar(e, agente, quien, &nombre, &motivo, orden, true).await?;
    let a = json!({ "nombre": nombre, "sistema": sistema, "iso": iso, "cpu": cpu, "ram_mb": ram_mb, "disco_gb": disco_gb, "red": "nat", "al_arrancar": false, "plantilla": plantilla });
    let r = pedir("vm_crear", a, if plantilla.is_some() { 1800 } else { 120 }).await?;
    let id = r["id"].as_str().unwrap_or("").to_string();
    {
        let c = e.0.datos.c();
        let _ = c.execute("INSERT OR REPLACE INTO vm_marcas (vm, de_pruebas, sistema, creador) VALUES (?1, 0, ?2, ?3)", params![id, sistema, agente]);
        let _ = c.execute("INSERT OR REPLACE INTO vm_permisos (agente, vm, nivel) VALUES (?1, ?2, 'controlar')", params![agente, id]);
    }
    crate::vms::despertador().notify_one();
    anotar(e, &format!("{quien} creó la máquina virtual «{nombre}» ({cpu} CPU, {ram_mb} MB, {disco_gb} GB{de}; aprobado por {por})"), &id);
    hecho(format!("Creada «{nombre}» (apagada; enciéndela con: crewdeck-vm encender \"{nombre}\"). Aprobado por {por}"))
}

fn dir_capturas(datos: &Ruta) -> PathBuf {
    datos.join("vms-capturas")
}

/// La captura de una VM encendida: la saca el ayudante y la deja en la carpeta de capturas, de donde se recoge y se borra.
async fn captura(e: &Estado, id: &str) -> Result<Vec<u8>, Fallo> {
    use std::os::unix::fs::PermissionsExt;
    let dir = dir_capturas(&e.0.config.datos);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    let r = pedir("vm_captura", json!({ "id": id }), 60).await?;
    let archivo = r["archivo"].as_str().unwrap_or("");
    if !archivo_valido(archivo) {
        return Err(fallo(StatusCode::BAD_GATEWAY, "El ayudante no devolvió la captura"));
    }
    let p = dir.join(archivo);
    let png = std::fs::read(&p).map_err(|x| fallo(StatusCode::BAD_GATEWAY, format!("No se pudo leer la captura: {x}")));
    let _ = std::fs::remove_file(&p);
    png
}

/// `<uuid>-<número>.png`, como lo nombra el ayudante.
fn archivo_valido(a: &str) -> bool {
    a.strip_suffix(".png").and_then(|r| r.get(..36).zip(r.get(36..))).is_some_and(|(u, n)| uuid_valido(u) && n.len() > 1 && n.starts_with('-') && n[1..].bytes().all(|b| b.is_ascii_digit()))
}

#[derive(Deserialize)]
struct Pedido {
    #[serde(default)]
    args: Vec<String>,
}

async fn orden(State((e, agente)): State<Agente>, Json(p): Json<Pedido>) -> Respuesta {
    let o = match leer(&p.args) {
        Ok(o) => o,
        Err(m) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))),
    };
    match atender(&e, agente, o).await {
        Ok(v) => (StatusCode::OK, Json(v)),
        // Rechazado o sin respuesta: no es un fallo de la petición.
        Err((StatusCode::OK, m)) => (StatusCode::OK, Json(json!({ "error": m, "estado": if m.starts_with("Rechazado") { "rechazado" } else { "caducado" } }))),
        Err((c, m)) => (c, Json(json!({ "error": m }))),
    }
}

/// Las rutas del socket de cada agente (las une `peticiones::escuchar`).
pub(crate) fn rutas() -> Router<Agente> {
    Router::new().route("/vm", post(orden))
}

// ---------- Lado root (ayudante) ----------

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

fn datos_root() -> PathBuf {
    PathBuf::from(std::env::var("CREWDECK_DATOS").unwrap_or_else(|_| "/var/lib/crewdeck".into()))
}

fn trozo(png: &mut Vec<u8>, tipo: &[u8; 4], datos: &[u8]) {
    png.extend((datos.len() as u32).to_be_bytes());
    png.extend(tipo);
    png.extend(datos);
    let mut c = flate2::Crc::new();
    c.update(tipo);
    c.update(datos);
    png.extend(c.sum().to_be_bytes());
}

/// PPM binario (P6, 8 bits, como lo da QEMU) → PNG.
pub(crate) fn ppm_a_png(d: &[u8]) -> Result<Vec<u8>, String> {
    use std::io::Write;
    let mal = || "La captura no tiene un formato conocido".to_string();
    let mut campos: Vec<&[u8]> = Vec::new();
    let mut i = 0;
    while campos.len() < 4 {
        while i < d.len() && d[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < d.len() && d[i] == b'#' {
            while i < d.len() && d[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let ini = i;
        while i < d.len() && !d[i].is_ascii_whitespace() {
            i += 1;
        }
        if ini == i {
            return Err(mal());
        }
        campos.push(&d[ini..i]);
    }
    // Un solo espacio tras el máximo, y luego los píxeles.
    i += 1;
    let n = |x: &[u8]| std::str::from_utf8(x).ok().and_then(|s| s.parse::<usize>().ok()).filter(|v| (1..=16384).contains(v));
    let (Some(w), Some(h)) = (n(campos[1]), n(campos[2])) else { return Err(mal()) };
    if campos[0] != b"P6" || campos[3] != b"255" || d.len() < i + w * h * 3 {
        return Err(mal());
    }
    let mut crudo = Vec::with_capacity((w * 3 + 1) * h);
    for fila in d[i..].chunks_exact(w * 3).take(h) {
        crudo.push(0);
        crudo.extend_from_slice(fila);
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(&crudo).map_err(|x| x.to_string())?;
    let idat = z.finish().map_err(|x| x.to_string())?;
    let mut png = PNG.to_vec();
    let mut ihdr = (w as u32).to_be_bytes().to_vec();
    ihdr.extend((h as u32).to_be_bytes());
    ihdr.extend([8, 2, 0, 0, 0]);
    trozo(&mut png, b"IHDR", &ihdr);
    trozo(&mut png, b"IDAT", &idat);
    trozo(&mut png, b"IEND", &[]);
    Ok(png)
}

/// `virsh screenshot` en una carpeta de root y el PNG, con dueño el de la carpeta de capturas, en ella.
fn captura_root(a: &Value) -> Result<Value, String> {
    use std::io::Write;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::os::unix::io::AsRawFd;
    let (u, estado) = propia(a)?;
    if estado != "encendida" {
        return Err("La máquina tiene que estar encendida para sacar una captura".into());
    }
    let tmp_dir = format!("{IMAGENES}/crewdeck/capturas");
    std::fs::create_dir_all(&tmp_dir).map_err(|x| x.to_string())?;
    let _ = std::fs::set_permissions(&tmp_dir, std::fs::Permissions::from_mode(0o700));
    let tmp = format!("{tmp_dir}/{u}");
    let _ = std::fs::remove_file(&tmp);
    let r = virsh(&["screenshot", &u, "--file", &tmp]);
    let leido = std::fs::read(&tmp);
    let _ = std::fs::remove_file(&tmp);
    r?;
    let crudo = leido.map_err(|x| format!("virsh no dejó la captura: {x}"))?;
    let png = if crudo.starts_with(PNG) { crudo } else { ppm_a_png(&crudo)? };
    // La carpeta es del usuario crewdeck: sin seguir enlaces, archivo nuevo (O_EXCL) y comprobando dónde quedó.
    let dir = dir_capturas(&datos_root());
    let m = std::fs::symlink_metadata(&dir).map_err(|_| "Falta la carpeta de capturas".to_string())?;
    if !m.file_type().is_dir() {
        return Err("La carpeta de capturas no es una carpeta".into());
    }
    let real = std::fs::canonicalize(&dir).map_err(|x| x.to_string())?;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let nombre = format!("{u}-{nanos}.png");
    let destino = real.join(&nombre);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&destino).map_err(|x| format!("No se pudo guardar la captura: {x}"))?;
    if std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd())).ok().as_deref() != Some(destino.as_path()) {
        let _ = f.set_len(0);
        return Err("La carpeta de capturas cambió de sitio: no se guarda".into());
    }
    std::os::unix::fs::fchown(&f, Some(m.uid()), Some(m.gid())).map_err(|x| x.to_string())?;
    f.write_all(&png).map_err(|x| x.to_string())?;
    Ok(json!({ "archivo": nombre }))
}

/// Las acciones de V5. `None` si no es de aquí.
pub fn atender_root(accion: &str, a: &Value) -> Option<Result<Value, String>> {
    Some(match accion {
        "vm_captura" => captura_root(a),
        _ => return None,
    })
}

// ---------- Administradores ----------

fn vm_id(id: &str) -> R<()> {
    if uuid_valido(id) {
        Ok(())
    } else {
        Err(error(StatusCode::NOT_FOUND, "Esa máquina no existe"))
    }
}

pub async fn permisos_ver(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>) -> R<Json<Value>> {
    admin(&e, &h)?;
    vm_id(&id)?;
    let c = e.0.datos.c();
    let agentes: Vec<(i64, String)> = c
        .prepare("SELECT id,nombre FROM agentes ORDER BY id")
        .and_then(|mut q| q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>())
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer"))?;
    let (de_pruebas, creador) = marca(&c, &id);
    let v: Vec<Value> = agentes.iter().map(|(a, n)| json!({ "id": a, "nombre": n, "nivel": nivel(&c, *a, &id), "crear": puede_crear(&c, *a) })).collect();
    let creador = creador.and_then(|x| agentes.iter().find(|(a, _)| *a == x)).map(|(a, n)| json!({ "id": a, "nombre": n }));
    Ok(Json(json!({ "agentes": v, "de_pruebas": de_pruebas, "creador": creador, "niveles": NIVELES })))
}

#[derive(Deserialize)]
pub struct CambioNivel {
    agente: i64,
    nivel: String,
}

pub async fn permiso_cambiar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>, Json(p): Json<CambioNivel>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    vm_id(&id)?;
    if !NIVELES.contains(&p.nivel.as_str()) {
        return Err(error(StatusCode::BAD_REQUEST, "Nivel no válido (prohibido, ver o controlar)"));
    }
    let nombre = {
        let c = e.0.datos.c();
        let nombre: String = c.query_row("SELECT nombre FROM agentes WHERE id=?1", [p.agente], |r| r.get(0)).map_err(|_| error(StatusCode::NOT_FOUND, "Ese agente no existe"))?;
        let r = if p.nivel == "prohibido" {
            c.execute("DELETE FROM vm_permisos WHERE agente=?1 AND vm=?2", params![p.agente, id])
        } else {
            c.execute("INSERT INTO vm_permisos (agente,vm,nivel) VALUES (?1,?2,?3) ON CONFLICT(agente,vm) DO UPDATE SET nivel=excluded.nivel", params![p.agente, id, p.nivel])
        };
        r.map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
        nombre
    };
    crate::bitacora::anotar(&e, "sistema", &format!("{} puso a {nombre} el permiso «{}» en una máquina virtual", yo.usuario, p.nivel), json!({ "ruta": "vms", "vm": id }));
    crate::api::refrescar_reglas(&e, &[p.agente]).await;
    Ok(Json(json!({ "agente": p.agente, "vm": id, "nivel": p.nivel })))
}

#[derive(Deserialize)]
pub struct Activo {
    activo: bool,
}

pub async fn de_pruebas_cambiar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>, Json(p): Json<Activo>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    vm_id(&id)?;
    e.0.datos
        .c()
        .execute("INSERT INTO vm_marcas (vm, de_pruebas) VALUES (?1, ?2) ON CONFLICT(vm) DO UPDATE SET de_pruebas=excluded.de_pruebas", params![id, p.activo])
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    let que = if p.activo { "marcó como «de pruebas» (los agentes vuelven a una instantánea sin aprobación)" } else { "quitó la marca «de pruebas» de" };
    crate::bitacora::anotar(&e, "sistema", &format!("{} {que} una máquina virtual", yo.usuario), json!({ "ruta": "vms", "vm": id }));
    Ok(Json(json!({ "vm": id, "de_pruebas": p.activo })))
}

pub async fn agente_ver(State(e): State<Estado>, h: HeaderMap, Path(agente): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    crate::api::fila(&e, agente)?;
    let c = e.0.datos.c();
    let vms: Vec<Value> = c
        .prepare("SELECT p.vm, p.nivel, COALESCE(m.creador=p.agente, 0) FROM vm_permisos p LEFT JOIN vm_marcas m ON m.vm=p.vm WHERE p.agente=?1 AND p.nivel<>'prohibido' ORDER BY p.vm")
        .and_then(|mut q| q.query_map([agente], |r| Ok(json!({ "id": r.get::<_, String>(0)?, "nivel": r.get::<_, String>(1)?, "creada": r.get::<_, bool>(2)? })))?.collect::<rusqlite::Result<Vec<_>>>())
        .unwrap_or_default();
    Ok(Json(json!({ "crear": puede_crear(&c, agente), "vms": vms })))
}

#[derive(Deserialize)]
pub struct CambioCrear {
    crear: bool,
}

pub async fn agente_cambiar(State(e): State<Estado>, h: HeaderMap, Path(agente): Path<i64>, Json(p): Json<CambioCrear>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let f = crate::api::fila(&e, agente)?;
    e.0.datos
        .c()
        .execute("INSERT INTO vm_agentes (agente, crear) VALUES (?1, ?2) ON CONFLICT(agente) DO UPDATE SET crear=excluded.crear", params![agente, p.crear])
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    let que = if p.crear { "dio a {} permiso para crear y borrar sus máquinas virtuales (con aprobación y PIN)" } else { "quitó a {} el permiso para crear máquinas virtuales" };
    crate::bitacora::anotar(&e, "sistema", &format!("{} {}", yo.usuario, que.replace("{}", &f.nombre)), json!({ "ruta": "vms", "agente": agente }));
    crate::api::refrescar_reglas(&e, &[agente]).await;
    Ok(Json(json!({ "agente": agente, "crear": p.crear })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn a(x: &[&str]) -> Vec<String> {
        x.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn niveles() {
        assert!(rango("prohibido") < rango("ver") && rango("ver") < rango("controlar"));
        assert_eq!(rango("pedir"), 0, "lo que no se conoce no da permiso");
        assert_eq!(rango(""), 0);
        assert_eq!(minimo(&Orden::Lista), 1);
        assert_eq!(minimo(&Orden::Captura("x".into())), 1);
        assert_eq!(minimo(&Orden::Estado("x".into())), 1);
        for o in ["encender", "apagar", "forzar", "reiniciar", "pausar", "seguir"] {
            let x = leer(&a(&[o, "Mi VM"])).unwrap();
            assert_eq!(x, Orden::Accion(ACCIONES.into_iter().find(|y| *y == o).unwrap(), "Mi VM".into()));
            assert_eq!(minimo(&x), 2, "{o}");
        }
        assert_eq!(minimo(&leer(&a(&["instantanea", "x", "antes"])).unwrap()), 2);
        assert_eq!(minimo(&leer(&a(&["volver", "x", "antes"])).unwrap()), 2);
        // crear y borrar no van por el nivel de la VM, sino por el permiso «crear».
        assert_eq!(minimo(&leer(&a(&["borrar", "x"])).unwrap()), 0);
    }

    #[test]
    fn lee_las_ordenes() {
        assert_eq!(leer(&a(&["lista"])).unwrap(), Orden::Lista);
        assert_eq!(leer(&a(&["captura", " pruebas "])).unwrap(), Orden::Captura("pruebas".into()));
        assert_eq!(leer(&a(&["instantánea", "x", "limpia"])).unwrap(), Orden::Instantanea("x".into(), "limpia".into()));
        assert_eq!(
            leer(&a(&["crear", "Prueba 1", "1", "512", "2"])).unwrap(),
            Orden::Crear { nombre: "Prueba 1".into(), cpu: 1, ram_mb: 512, disco_gb: 2, origen: None }
        );
        assert_eq!(
            leer(&a(&["crear", "p", "2", "1024", "8", "alpine-virt-3.21.0-x86_64.iso"])).unwrap(),
            Orden::Crear { nombre: "p".into(), cpu: 2, ram_mb: 1024, disco_gb: 8, origen: Some("alpine-virt-3.21.0-x86_64.iso".into()) }
        );
        assert!(matches!(leer(&a(&["crear", "p", "1", "512", "2", "Ubuntu limpio"])).unwrap(), Orden::Crear { origen: Some(_), .. }));
        for mal in [
            vec![], vec!["borrar_todo"], vec!["lista", "x"], vec!["estado"], vec!["estado", ""], vec!["encender", "a", "b"], vec!["volver", "x"],
            vec!["crear", "x", "1", "512"], vec!["crear", "a'b", "1", "512", "2"], vec!["crear", "x", "0", "512", "2"], vec!["crear", "x", "1", "-5", "2"],
            vec!["crear", "x", "1", "64", "2"], vec!["crear", "x", "1", "512", "dos"], vec!["crear", "x", "1", "512", "2", "../../etc/passwd"],
            vec!["crear", "x", "1", "512", "2", "a;b.iso"], vec!["crear", "-x", "1", "512", "2"], vec!["instantanea", "x", "<b>"], vec!["estado", "a\0b"],
        ] {
            assert!(leer(&a(&mal)).is_err(), "{mal:?}");
        }
        assert!(leer(&a(&["estado", &"x".repeat(201)])).is_err());
    }

    #[test]
    fn archivos_de_captura() {
        assert!(archivo_valido("0c6f1f2a-7d1b-4c55-9a01-000000000001-1766300000123.png"));
        for m in ["", "x.png", "0c6f1f2a-7d1b-4c55-9a01-000000000001.png", "0c6f1f2a-7d1b-4c55-9a01-000000000001-.png", "0c6f1f2a-7d1b-4c55-9a01-000000000001-12/../x.png", "../0c6f1f2a-7d1b-4c55-9a01-000000000001-1.png", "0c6f1f2a-7d1b-4c55-9a01-000000000001-1.ppm"] {
            assert!(!archivo_valido(m), "{m}");
        }
        assert!(atender_root("vm_captura", &json!({ "id": "../../etc" })).unwrap().is_err());
        assert!(atender_root("vm_otra", &json!({})).is_none());
    }

    #[test]
    fn ppm_a_png_valido() {
        use std::io::Read;
        let ppm = [b"P6\n# QEMU\n2 1\n255\n".as_slice(), &[255, 0, 0, 0, 0, 255]].concat();
        let png = ppm_a_png(&ppm).unwrap();
        assert!(png.starts_with(PNG));
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(&png[16..24], &[0, 0, 0, 2, 0, 0, 0, 1]);
        // IEND con su CRC de siempre.
        assert_eq!(&png[png.len() - 12..], &[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82]);
        let largo = u32::from_be_bytes(png[33..37].try_into().unwrap()) as usize;
        assert_eq!(&png[37..41], b"IDAT");
        let mut crudo = Vec::new();
        flate2::read::ZlibDecoder::new(&png[41..41 + largo]).read_to_end(&mut crudo).unwrap();
        assert_eq!(crudo, vec![0, 255, 0, 0, 0, 0, 255]);
        for mal in [b"P5\n2 1\n255\n\0\0".as_slice(), b"P6\n2 1\n65535\n", b"P6\n2 1\n255\n\x01\x02", b"P6\n0 1\n255\n", b"hola", b""] {
            assert!(ppm_a_png(mal).is_err(), "{:?}", String::from_utf8_lossy(mal));
        }
    }

    #[test]
    fn tablas() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch("PRAGMA foreign_keys=ON; CREATE TABLE agentes (id INTEGER PRIMARY KEY, nombre TEXT);").unwrap();
        crate::vms::crear_tablas(&c).unwrap();
        c.execute("INSERT INTO agentes VALUES (1,'eco'),(2,'otro')", []).unwrap();
        c.execute("INSERT INTO vm_permisos VALUES (1,'v','permitido')", []).unwrap();
        crear_tablas(&c).unwrap();
        crear_tablas(&c).unwrap();
        assert_eq!(nivel(&c, 1, "v"), "controlar", "lo de antes pasa a los niveles nuevos");
        assert_eq!(nivel(&c, 2, "v"), "prohibido", "por defecto");
        assert!(!puede_crear(&c, 1));
        c.execute("INSERT INTO vm_agentes VALUES (1,1)", []).unwrap();
        c.execute("INSERT INTO vm_marcas (vm, de_pruebas, creador) VALUES ('v',1,1)", []).unwrap();
        assert!(puede_crear(&c, 1) && marca(&c, "v") == (true, Some(1)));
        assert_eq!(marca(&c, "otra"), (false, None));
        // Al borrar el agente se van sus permisos y la VM se queda sin creador.
        c.execute("DELETE FROM agentes WHERE id=1", []).unwrap();
        assert!(!puede_crear(&c, 1) && nivel(&c, 1, "v") == "prohibido" && marca(&c, "v") == (true, None));
    }
}
