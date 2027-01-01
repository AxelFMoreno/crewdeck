//! Fase 3, E1: los agentes piden comandos en otros equipos (DISENO §5.5).
//! Cada agente tiene su propio socket (`/run/crewdeck/nucleo.sock` dentro de su contenedor): el núcleo sabe quién
//! pregunta por el socket que usa. Permisos por agente y equipo (*permitido* / *pedir* / *prohibido*), aprobación en
//! la sala del turno, lo ejecuta Crewdeck y todo queda en el historial.

use crate::api::{admin, error, Error, Estado, R};
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const DESTINO: &str = "/run/crewdeck";
const ACCIONES: [&str; 1] = ["ssh"];
const NIVELES: [&str; 3] = ["prohibido", "pedir", "permitido"];
/// Cuánto espera el agente a que alguien responda (su turno entero dura como mucho 15 min).
const ESPERA_APROBACION: Duration = Duration::from_secs(10 * 60);
const VENTANA: Duration = Duration::from_secs(15 * 60);
const MAX_COMANDOS: usize = 20;
const MAX_SALIDA: usize = 16 * 1024;
const SEGUNDOS_COMANDO: u64 = 120;

/// El programa que usa el agente (Node, que va en la imagen de Claude Code).
const CLIENTE: &str = r#"#!/usr/bin/env node
// crewdeck-ssh: pide a Crewdeck comandos en otro equipo. Lo ejecuta Crewdeck (con aprobación si hace falta).
const http = require('http');
const a = process.argv.slice(2);
function uso() {
  console.error('Uso: crewdeck-ssh "<equipo>" "<motivo>" "<comando>" ["<comando>"…]\n     crewdeck-ssh --equipos   (equipos y tu permiso en cada uno)');
  process.exit(2);
}
function pedir(metodo, ruta, cuerpo) {
  return new Promise((ok, mal) => {
    const d = cuerpo ? JSON.stringify(cuerpo) : null;
    const r = http.request({ socketPath: '/run/crewdeck/nucleo.sock', path: ruta, method: metodo,
      headers: d ? { 'content-type': 'application/json', 'content-length': Buffer.byteLength(d) } : {} }, (res) => {
      let t = '';
      res.on('data', (c) => { t += c; });
      res.on('end', () => { try { ok(JSON.parse(t)); } catch { ok({ error: t || ('HTTP ' + res.statusCode) }); } });
    });
    r.on('error', mal);
    if (d) r.write(d);
    r.end();
  });
}
(async () => {
  if (a[0] === '--equipos') {
    const r = await pedir('GET', '/equipos');
    if (r.error) { console.error(r.error); process.exit(1); }
    for (const e of r.equipos) console.log(`${e.nombre}\t${e.ssh}`);
    return;
  }
  if (a.length < 3) uso();
  console.error('Pidiendo a Crewdeck… (si hace falta aprobación, espera a que respondan en el chat)');
  const r = await pedir('POST', '/ssh', { equipo: a[0], motivo: a[1], comandos: a.slice(2) });
  if (r.error) { console.error(r.error); process.exit(1); }
  if (r.estado !== 'hecho') {
    console.error(r.estado === 'rechazado' ? 'Rechazado' + (r.comentario ? ': ' + r.comentario : '') : 'Sin respuesta a tiempo: no se ejecutó nada');
    process.exit(1);
  }
  for (const x of r.resultados) {
    console.log(`$ ${x.comando}`);
    if (x.salida) console.log(x.salida.replace(/\n$/, ''));
    if (x.codigo !== 0) console.log(`(código de salida ${x.codigo})`);
  }
  process.exit(r.codigo === 0 ? 0 : 1);
})().catch((e) => { console.error('No se pudo hablar con Crewdeck: ' + e.message); process.exit(1); });
"#;

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    let r = c.execute_batch(
        "CREATE TABLE IF NOT EXISTS equipo_permisos (
           agente INTEGER NOT NULL REFERENCES agentes(id) ON DELETE CASCADE,
           equipo INTEGER NOT NULL REFERENCES equipos(id) ON DELETE CASCADE,
           accion TEXT NOT NULL, nivel TEXT NOT NULL, PRIMARY KEY (agente, equipo, accion));
         CREATE TABLE IF NOT EXISTS aprobaciones (
           id INTEGER PRIMARY KEY, agente INTEGER, agente_nombre TEXT NOT NULL, equipo INTEGER, equipo_nombre TEXT NOT NULL,
           sala INTEGER, mensaje INTEGER, motivo TEXT NOT NULL, comandos TEXT NOT NULL, estado TEXT NOT NULL,
           comentario TEXT, decidido_por TEXT, decidido_en INTEGER, codigo INTEGER, creada INTEGER NOT NULL);
         CREATE INDEX IF NOT EXISTS aprobaciones_mensaje ON aprobaciones(mensaje);
         CREATE TABLE IF NOT EXISTS ssh_historial (
           id INTEGER PRIMARY KEY, momento INTEGER NOT NULL, agente INTEGER, agente_nombre TEXT NOT NULL,
           equipo INTEGER, equipo_nombre TEXT NOT NULL, motivo TEXT NOT NULL, comandos TEXT NOT NULL,
           como TEXT NOT NULL, aprobado_por TEXT, aprobacion INTEGER, resultados TEXT, codigo INTEGER, duracion_ms INTEGER);",
    );
    // Añadida con E3: en bases de antes falla si ya existe, y no pasa nada.
    let _ = c.execute("ALTER TABLE aprobaciones ADD COLUMN peligros TEXT", []);
    // V5 de las VMs: crear o borrar una máquina se aprueba con el PIN, también en el panel.
    let _ = c.execute("ALTER TABLE aprobaciones ADD COLUMN pide_pin INTEGER NOT NULL DEFAULT 0", []);
    // Revisión externa, punto 2: los scripts que ejecuta, con su contenido y su huella al pedir la aprobación.
    let _ = c.execute("ALTER TABLE aprobaciones ADD COLUMN guiones TEXT", []);
    // Revisión externa, punto 5: quién despertó al agente que pide (otro agente o el usuario).
    let _ = c.execute("ALTER TABLE aprobaciones ADD COLUMN origen TEXT", []);
    // Auditoría 2026-12: de dónde viene la aprobación («ssh», «despliegue», «vm»). Solo las de SSH abren la ventana de 15 min.
    let _ = c.execute("ALTER TABLE aprobaciones ADD COLUMN clase TEXT", []);
    r
}

// ---------- Estado en memoria ----------

/// agente → sala del turno en curso.
const CLIENTE_DESPLEGAR: &str = r#"#!/usr/bin/env node
// crewdeck-desplegar: despliega un proyecto con su receta de Crewdeck (o vuelve a la versión anterior).
const http = require('http');
const a = process.argv.slice(2);
function uso() {
  console.error('Uso: crewdeck-desplegar --lista\n     crewdeck-desplegar "<receta>" "<motivo>"\n     crewdeck-desplegar --volver "<receta>" "<motivo>"');
  process.exit(2);
}
function pedir(metodo, ruta, cuerpo) {
  return new Promise((ok, mal) => {
    const d = cuerpo ? JSON.stringify(cuerpo) : null;
    const r = http.request({ socketPath: '/run/crewdeck/nucleo.sock', path: ruta, method: metodo,
      headers: d ? { 'content-type': 'application/json', 'content-length': Buffer.byteLength(d) } : {} }, (res) => {
      let t = '';
      res.on('data', (c) => { t += c; });
      res.on('end', () => { try { ok(JSON.parse(t)); } catch { ok({ error: t || ('HTTP ' + res.statusCode) }); } });
    });
    r.on('error', mal);
    if (d) r.write(d);
    r.end();
  });
}
(async () => {
  if (a[0] === '--lista') {
    const r = await pedir('GET', '/despliegues');
    if (!r.recetas || !r.recetas.length) return console.log('No hay recetas de despliegue para tus repositorios.');
    for (const x of r.recetas) console.log(`${x.nombre}: ${x.repo} (${x.rama}) → ${x.equipo}${x.produccion ? ' [producción]' : ''} · en marcha: ${x.actual || 'nada aún'}${x.pide_aprobacion ? ' · pide aprobación' : ''}`);
    return;
  }
  let volver = false;
  if (a[0] === '--volver') { volver = true; a.shift(); }
  if (!a[0] || !a[1]) uso();
  console.error(volver ? 'Volviendo a la versión anterior… (si pide aprobación, espera la respuesta en la sala)' : 'Desplegando… (si pide aprobación, espera la respuesta en la sala)');
  const r = await pedir('POST', '/despliegues', { receta: a[0], motivo: a[1], volver });
  if (r.error) { console.error(r.error); process.exit(1); }
  if (r.estado === 'hecho') { console.log(`Hecho: v${r.version} en marcha.\n${r.salida || ''}`); return; }
  if (r.estado === 'rechazado') { console.error('Rechazado: no se desplegó.'); process.exit(1); }
  if (r.estado === 'caducado') { console.error('Nadie respondió a tiempo: no se desplegó.'); process.exit(1); }
  if (r.estado === 'sin_turno') { console.error('Solo se puede desplegar durante un turno en una sala.'); process.exit(1); }
  console.error(`Falló.\n${r.salida || ''}`); process.exit(1);
})().catch((e) => { console.error('No se pudo hablar con Crewdeck: ' + e.message); process.exit(1); });
"#;

const CLIENTE_NOTA: &str = r#"#!/usr/bin/env node
// crewdeck-nota: notas compartidas de Crewdeck. Guardar solo cuando alguien te lo pide en el chat.
const http = require('http');
const a = process.argv.slice(2);
function uso() {
  console.error('Uso: crewdeck-nota guardar "<título>" [--carpeta "<a/b>"] [--etiqueta <e>]…   (el texto, en Markdown, por la entrada estándar)\n     crewdeck-nota buscar "<texto>"\n     crewdeck-nota ver <id>');
  process.exit(2);
}
function pedir(metodo, ruta, cuerpo) {
  return new Promise((ok, mal) => {
    const d = cuerpo ? JSON.stringify(cuerpo) : null;
    const r = http.request({ socketPath: '/run/crewdeck/nucleo.sock', path: ruta, method: metodo,
      headers: d ? { 'content-type': 'application/json', 'content-length': Buffer.byteLength(d) } : {} }, (res) => {
      let t = '';
      res.on('data', (c) => { t += c; });
      res.on('end', () => { try { ok(JSON.parse(t)); } catch { ok({ error: t || ('HTTP ' + res.statusCode) }); } });
    });
    r.on('error', mal);
    if (d) r.write(d);
    r.end();
  });
}
function entrada() {
  return new Promise((ok) => {
    if (process.stdin.isTTY) return ok('');
    let t = '';
    process.stdin.setEncoding('utf8');
    process.stdin.on('data', (c) => { t += c; });
    process.stdin.on('end', () => ok(t));
  });
}
(async () => {
  const orden = a[0];
  if (orden === 'guardar') {
    if (!a[1]) uso();
    const p = { titulo: a[1], carpeta: '', etiquetas: [] };
    for (let i = 2; i < a.length; i++) {
      if (a[i] === '--carpeta' && a[i + 1] !== undefined) p.carpeta = a[++i];
      else if (a[i] === '--etiqueta' && a[i + 1] !== undefined) p.etiquetas.push(a[++i]);
      else uso();
    }
    p.cuerpo = await entrada();
    const r = await pedir('POST', '/notas', p);
    if (r.error) { console.error(r.error); process.exit(1); }
    console.log(`${r.actualizada ? 'Actualizada' : 'Guardada'} la nota ${r.id}: ${r.titulo}`);
  } else if (orden === 'buscar') {
    const r = await pedir('GET', '/notas?q=' + encodeURIComponent(a.slice(1).join(' ')));
    if (r.error) { console.error(r.error); process.exit(1); }
    if (!r.notas.length) console.log('Ninguna nota compartida coincide.');
    for (const n of r.notas) console.log(`${n.id}\t${n.carpeta ? n.carpeta + '/' : ''}${n.titulo}\t(${n.autor})\t${n.extracto}`);
  } else if (orden === 'ver' && /^\d+$/.test(a[1] || '')) {
    const r = await pedir('GET', '/notas/' + a[1]);
    if (r.error) { console.error(r.error); process.exit(1); }
    console.log(`# ${r.titulo}\n(${r.carpeta || 'sin carpeta'}; etiquetas: ${r.etiquetas.join(', ') || 'ninguna'}; de ${r.autor})\n\n${r.cuerpo}`);
  } else uso();
})().catch((e) => { console.error('No se pudo hablar con Crewdeck: ' + e.message); process.exit(1); });
"#;

const CLIENTE_PROBAR: &str = r#"#!/usr/bin/env node
// crewdeck-probar: abre una web en la caja de pruebas de Crewdeck (Chromium en otro contenedor) y guarda la captura.
const http = require('http'), fs = require('fs');
const a = process.argv.slice(2);
function uso() {
  console.error('Uso: crewdeck-probar "<url>" [--movil] [--completa] [--salida <archivo.png>]');
  process.exit(2);
}
const p = { url: '', movil: false, completa: false };
let salida = '';
for (let i = 0; i < a.length; i++) {
  if (a[i] === '--movil') p.movil = true;
  else if (a[i] === '--completa') p.completa = true;
  else if (a[i] === '--salida' && a[i + 1] !== undefined) salida = a[++i];
  else if (!p.url && !a[i].startsWith('--')) p.url = a[i];
  else uso();
}
if (!p.url) uso();
const d = JSON.stringify(p);
const r = http.request({ socketPath: '/run/crewdeck/nucleo.sock', path: '/probar', method: 'POST',
  headers: { 'content-type': 'application/json', 'content-length': Buffer.byteLength(d) } }, (res) => {
  const partes = [];
  res.on('data', (c) => partes.push(c));
  res.on('end', () => {
    let v;
    try { v = JSON.parse(Buffer.concat(partes).toString()); } catch { v = { error: 'HTTP ' + res.statusCode }; }
    if (v.error && !v.captura && v.estado == null) { console.error(v.error); process.exit(1); }
    if (v.captura) {
      const f = salida || `captura-${new Date().toISOString().replace(/[:.]/g, '-')}.png`;
      fs.writeFileSync(f, Buffer.from(v.captura, 'base64'));
      v.captura = f;
    }
    console.log(JSON.stringify(v, null, 2));
    process.exit(v.error ? 1 : 0);
  });
});
r.on('error', (e) => { console.error('No se pudo hablar con Crewdeck: ' + e.message); process.exit(1); });
r.write(d);
r.end();
"#;

static EN_TURNO: Mutex<Option<HashMap<i64, i64>>> = Mutex::new(None);
/// agente en turno → quién lo despertó (tipo, nombre): las aprobaciones lo enseñan.
static ORIGEN: Mutex<Option<HashMap<i64, (String, String)>>> = Mutex::new(None);
/// aprobación → quien espera la respuesta.
static ESPERAS: Mutex<Option<HashMap<i64, tokio::sync::oneshot::Sender<Decision>>>> = Mutex::new(None);
/// (agente, equipo, tipo de orden) → hasta cuándo vale «Aprobar 15 min» y quién lo aprobó (ver `tipos_orden`).
static VENTANAS: Mutex<Option<HashMap<(i64, i64, &'static str), (Instant, String)>>> = Mutex::new(None);
/// (agente, equipo) → carpetas donde vale la ventana de «archivos» (revisión externa, punto 4).
static CARPETAS: Mutex<Option<HashMap<(i64, i64), std::collections::BTreeSet<String>>>> = Mutex::new(None);
/// Agentes con su socket ya escuchando.
static SOCKETS: Mutex<Option<HashSet<i64>>> = Mutex::new(None);

fn con<T: Default, X>(m: &Mutex<Option<T>>, f: impl FnOnce(&mut T) -> X) -> X {
    let mut g = m.lock().unwrap_or_else(|x| x.into_inner());
    f(g.get_or_insert_with(T::default))
}

/// Lo llama el chat al empezar y acabar el turno de un agente en una sala.
pub fn en_turno(agente: i64, sala: Option<i64>) {
    if sala.is_none() {
        con(&ORIGEN, |m| m.remove(&agente));
    }
    con(&EN_TURNO, |m| match sala {
        Some(s) => {
            m.insert(agente, s);
        }
        None => {
            m.remove(&agente);
        }
    });
}

/// Lo llama el chat al preparar el turno: quién despertó al agente.
pub fn poner_origen(agente: i64, origen: Option<(String, String)>) {
    con(&ORIGEN, |m| match origen {
        Some(o) => {
            m.insert(agente, o);
        }
        None => {
            m.remove(&agente);
        }
    });
}

/// Guarda en la aprobación quién despertó al agente y devuelve la frase para el chat («, a raíz de …»). Si fue otro
/// agente se dice bien claro: el usuario aprueba algo que no pidió él.
fn guardar_origen(c: &rusqlite::Connection, id: i64, agente: i64) -> String {
    let Some((tipo, nombre)) = con(&ORIGEN, |m| m.get(&agente).cloned()) else { return String::new() };
    let _ = c.execute("UPDATE aprobaciones SET origen=?1 WHERE id=?2", params![json!({ "tipo": tipo, "nombre": nombre }).to_string(), id]);
    frase_origen(&tipo, &nombre)
}

fn frase_origen(tipo: &str, nombre: &str) -> String {
    match tipo {
        "agente" => format!(" (a raíz de un mensaje del agente {nombre}, no tuyo)"),
        "usuario" => format!(" (a raíz de un mensaje de {nombre})"),
        _ => String::new(),
    }
}

#[derive(Debug)]
struct Decision {
    aprobar: bool,
    comentario: Option<String>,
    por: String,
}

// ---------- Lo peligroso (E3) ----------

/// Por qué un comando es peligroso (vacío si no lo es). Siempre pide aprobación y, al aprobar, escribir el nombre del equipo.
/// Es una red de seguridad, no una barrera: «permitido» equivale a una shell en ese equipo. Antes de comparar se quitan
/// comillas y barras invertidas (`r''eboot`, `\reboot`) y la ruta de los ejecutables (`/sbin/reboot`); `sudo`, `env` o
/// `busybox` delante no cambian nada porque se buscan palabras sueltas.
pub(crate) fn peligros(comando: &str) -> Vec<&'static str> {
    let c: String = comando.to_lowercase().chars().filter(|x| !"'\"\\".contains(*x)).collect();
    // Palabras sueltas (separadas por espacios y por ; & | ( ) ` < > { } $), sin la ruta del ejecutable.
    let palabras: Vec<&str> = c
        .split(|x: char| x.is_whitespace() || ";&|()`<>{}$".contains(x))
        .map(|w| if w.starts_with('/') || w.starts_with("./") { w.rsplit('/').next().unwrap_or(w) } else { w })
        .filter(|w| !w.is_empty())
        .collect();
    let hay = |w: &str| palabras.contains(&w);
    let seguidas = |a: &str, b: &str| palabras.windows(2).any(|v| v[0] == a && v[1] == b);
    let mut v = vec![];
    if hay("shutdown") || hay("poweroff") || hay("halt") || seguidas("systemctl", "poweroff") || seguidas("systemctl", "halt") || seguidas("init", "0") || seguidas("telinit", "0") {
        v.push("apaga el equipo");
    }
    if palabras.iter().any(|w| w.starts_with("poweroff.") || w.starts_with("halt.") || w.starts_with("shutdown.")) {
        v.push("apaga el equipo");
    }
    if palabras.iter().any(|w| w.starts_with("reboot.") || w.starts_with("kexec.") || w.starts_with("ctrl-alt-del.") || w.starts_with("systemd-reboot")) || hay("reboot") || hay("kexec") || seguidas("systemctl", "reboot") || seguidas("systemctl", "kexec") || seguidas("init", "6") || seguidas("telinit", "6") || c.contains("sysrq-trigger") {
        v.push("reinicia el equipo");
    }
    if palabras.windows(2).any(|w| w[0] == "rm" && w[1].starts_with('-') && w[1].contains('r') && w[1].contains('f')) || (hay("rm") && (hay("-r") || hay("--recursive")) && (hay("-f") || hay("--force"))) {
        v.push("borra carpetas sin preguntar (rm -rf)");
    } else if hay("rm") && palabras.iter().any(|w| *w == "--recursive" || (w.starts_with('-') && !w.starts_with("--") && w.contains('r'))) {
        // Revisión externa, punto 9: también sin -f (con -r ya borra carpetas enteras).
        v.push("borra carpetas enteras (rm -r)");
    }
    if (hay("docker") || hay("podman")) && (seguidas("volume", "rm") || seguidas("volume", "prune") || seguidas("system", "prune") || hay("--volumes") || (hay("compose") && hay("down") && hay("-v"))) {
        v.push("borra volúmenes o datos de Docker");
    }
    if palabras.iter().any(|w| w.starts_with("mkfs") || *w == "wipefs" || *w == "fdisk" || *w == "parted" || *w == "sgdisk") {
        v.push("formatea o cambia particiones");
    }
    if hay("dd") && palabras.iter().any(|w| w.starts_with("of=/dev/")) || c.contains("> /dev/sd") || c.contains(">/dev/sd") || c.contains("> /dev/nvme") || c.contains(">/dev/nvme") || hay("shred") || hay("blkdiscard") {
        v.push("escribe directamente en un disco");
    }
    // Revisión externa, punto 9: cifrar, borrar o destruir discos y volúmenes.
    if (hay("cryptsetup") && (hay("luksformat") || hay("erase") || hay("lukserase") || hay("reencrypt") || hay("luksremovekey") || hay("lukskillslot")))
        || hay("lvremove") || hay("vgremove") || hay("pvremove") || seguidas("zpool", "destroy") || seguidas("zpool", "labelclear") || seguidas("zfs", "destroy")
        || (hay("mdadm") && (hay("--zero-superblock") || hay("--fail") || hay("--remove") || hay("--stop"))) || (hay("btrfs") && seguidas("device", "delete"))
    {
        v.push("borra o cifra discos o volúmenes (LVM, ZFS, RAID, LUKS)");
    }
    // Código que se pasa entero a un intérprete: no se puede revisar orden por orden.
    let interprete = |w: &str| w.starts_with("python") || matches!(w, "perl" | "ruby" | "node" | "nodejs" | "php" | "lua" | "deno" | "bun");
    if palabras.windows(2).any(|v| interprete(v[0]) && matches!(v[1], "-c" | "-e" | "-r" | "--eval" | "-E" | "eval")) {
        v.push("ejecuta código de un intérprete (python -c, perl -e…)");
    }
    if hay("find") && hay("-delete") {
        v.push("borra carpetas sin preguntar (find -delete)");
    }
    // Órdenes que no se pueden revisar porque se arman al ejecutarse.
    if hay("eval") || (hay("base64") && (hay("-d") || hay("--decode"))) || (hay("xxd") && hay("-r")) {
        v.push("ejecuta una orden escondida (eval/base64)");
    }
    v
}

fn peligros_de(comandos: &[String]) -> Vec<String> {
    let mut v: Vec<String> = comandos.iter().flat_map(|c| peligros(c)).map(String::from).collect();
    if comandos.iter().any(|c| crate::tipos_orden::demasiados_guiones(c)) {
        v.push("usa más de 5 scripts: solo se muestran los 5 primeros".into());
    }
    v.dedup();
    v.sort();
    v.dedup();
    v
}

// ---------- Permisos ----------

pub(crate) fn nivel(e: &Estado, agente: i64, equipo: i64, accion: &str) -> String {
    e.0.datos
        .c()
        .query_row("SELECT nivel FROM equipo_permisos WHERE agente=?1 AND equipo=?2 AND accion=?3", params![agente, equipo, accion], |r| r.get(0))
        .unwrap_or_else(|_| "prohibido".into())
}

/// Quién abrió la ventana de 15 min, si sigue abierta para **todos** los tipos de estas órdenes. Si alguna es
/// «otro» o «energia», nunca (se aprueba de una en una).
fn ventana(agente: i64, equipo: i64, tipos: &crate::tipos_orden::Tipos, comandos: &[String]) -> Option<String> {
    if !crate::tipos_orden::con_ventana(tipos) {
        return None;
    }
    // «archivos» solo dentro de las carpetas de lo que se aprobó.
    if tipos.contains(crate::tipos_orden::ARCHIVOS) {
        let pedidas = crate::tipos_orden::carpetas(comandos)?;
        let abiertas = con(&CARPETAS, |m| m.get(&(agente, equipo)).cloned())?;
        if !crate::tipos_orden::dentro_de(&pedidas, &abiertas) {
            return None;
        }
    }
    con(&VENTANAS, |m| {
        m.retain(|_, (hasta, _)| *hasta > Instant::now());
        let mut por: Vec<String> = vec![];
        for t in tipos {
            let (_, p) = m.get(&(agente, equipo, *t))?;
            if !por.contains(p) {
                por.push(p.clone());
            }
        }
        Some(por.join(", "))
    })
}

/// Revisión externa, punto 3: con la ventana de «archivos», compara en el equipo las **rutas reales** (`realpath -m`)
/// de lo que se escribe con las de las carpetas aprobadas: un enlace simbólico dentro de una carpeta permitida que
/// apunte fuera no queda cubierto. Si algo falla, false (se vuelve a preguntar).
async fn rutas_reales_dentro(e: &Estado, agente: i64, equipo: i64, comandos: &[String]) -> bool {
    let Some(escritas) = crate::tipos_orden::rutas_escritas(comandos) else { return false };
    let Some(abiertas) = con(&CARPETAS, |m| m.get(&(agente, equipo)).cloned()) else { return false };
    let abiertas: Vec<String> = abiertas.into_iter().collect();
    let todas: Vec<&str> = escritas.iter().map(|(r, _)| r.as_str()).chain(abiertas.iter().map(|s| s.as_str())).collect();
    if todas.is_empty() || todas.len() > 200 {
        return false;
    }
    let orden = format!(
        "for f in {}; do r=$(realpath -m -- \"$f\" 2>/dev/null) || r=CREWDECK-ERROR; printf '%s\\n' \"$r\"; done",
        todas.iter().map(|r| ruta_remota(r)).collect::<Vec<_>>().join(" ")
    );
    let (codigo, salida) = crate::equipos::ejecutar(e, equipo, &orden, 20).await;
    let lineas: Vec<&str> = salida.lines().collect();
    if codigo != 0 || lineas.len() != todas.len() || lineas.iter().any(|l| !l.starts_with('/')) {
        return false;
    }
    let (reales_esc, reales_abi) = lineas.split_at(escritas.len());
    let pedidas: std::collections::BTreeSet<String> =
        reales_esc.iter().zip(&escritas).map(|(real, (_, es_dir))| crate::tipos_orden::carpeta_de_pub(real, *es_dir)).collect();
    let abiertas: std::collections::BTreeSet<String> = reales_abi.iter().map(|s| s.to_string()).collect();
    crate::tipos_orden::dentro_de(&pedidas, &abiertas)
}

/// Los tipos con ventana de 15 min abierta para ese agente en ese equipo.
fn tipos_en_ventana(agente: i64, equipo: i64) -> Vec<&'static str> {
    con(&VENTANAS, |m| {
        m.retain(|_, (hasta, _)| *hasta > Instant::now());
        let mut v: Vec<&'static str> = m.keys().filter(|(a, e, _)| *a == agente && *e == equipo).map(|k| k.2).collect();
        v.sort();
        v
    })
}

/// Si el turno en curso del agente lo pidió un miembro (no administrador): el último mensaje de una persona en la
/// sala del turno es de alguien que no es admin (o de una cuenta ya borrada). Entonces nada se ejecuta sin aprobación:
/// «permitido» pasa a «pedir» y no valen las ventanas de 15 min (si no, un miembro usaría al agente como administrador).
/// La sala del turno en curso del agente (None si no está en un turno).
pub(crate) fn sala_en_turno(agente: i64) -> Option<i64> {
    con(&EN_TURNO, |m| m.get(&agente).copied())
}

pub(crate) fn turno_de_miembro(e: &Estado, agente: i64) -> bool {
    let Some(sala) = con(&EN_TURNO, |m| m.get(&agente).copied()) else { return false };
    miembro_en_turno(&e.0.datos.c(), sala, agente)
}

/// Segunda auditoría (baja, carrera): no basta con el último mensaje. Si en lo que lee este turno (lo posterior a lo
/// que el agente ya vio) escribió algún miembro, cuenta como pedido por un miembro aunque después escriba un admin.
fn miembro_en_turno(c: &rusqlite::Connection, sala: i64, agente: i64) -> bool {
    c.query_row(
        "SELECT EXISTS (SELECT 1 FROM mensajes m LEFT JOIN usuarios u ON u.id=m.de_id
           WHERE m.sala=?1 AND m.de_tipo='usuario' AND COALESCE(u.rol,'miembro')<>'administrador'
             AND (m.id > COALESCE((SELECT visto FROM sala_agente WHERE sala=?1 AND agente=?2),0)
                  OR m.id = (SELECT MAX(id) FROM mensajes WHERE sala=?1 AND de_tipo='usuario')))",
        params![sala, agente],
        |r| r.get::<_, bool>(0),
    )
    .unwrap_or(true)
}

// ---------- Socket de cada agente ----------

pub fn dir_socket(datos: &std::path::Path, agente: i64) -> PathBuf {
    datos.join("sockets").join(format!("agente-{agente}"))
}

/// Carpeta del socket (se monta en el contenedor) y, si no está ya, el servidor que escucha en ella.
pub fn asegurar(e: &Estado, agente: i64) -> PathBuf {
    let d = dir_socket(&e.0.config.datos, agente);
    let _ = std::fs::create_dir_all(&d);
    if con(&SOCKETS, |s| s.insert(agente)) {
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let e = e.clone();
            let d2 = d.clone();
            rt.spawn(async move {
                if let Err(m) = escuchar(e, agente, d2).await {
                    eprintln!("Socket del agente {agente}: {m}");
                    con(&SOCKETS, |s| s.remove(&agente));
                }
            });
        } else {
            con(&SOCKETS, |s| s.remove(&agente));
        }
    }
    d
}

async fn escuchar(e: Estado, agente: i64, d: PathBuf) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755));
    let (cli_modelar, cli_multimedia) = (crate::herramientas::cliente_modelar(), crate::herramientas::cliente_multimedia());
    for (nombre, texto) in [
        ("crewdeck-ssh", CLIENTE),
        ("crewdeck-nota", CLIENTE_NOTA),
        ("crewdeck-desplegar", CLIENTE_DESPLEGAR),
        ("crewdeck-probar", CLIENTE_PROBAR),
        ("crewdeck-vm", crate::vms_agentes::CLIENTE),
        ("crewdeck-docker", crate::docker_agentes::CLIENTE),
        ("crewdeck-modelar", cli_modelar.as_str()),
        ("crewdeck-multimedia", cli_multimedia.as_str()),
        ("crewdeck-buscar", crate::herramientas::CLIENTE_BUSCAR),
    ] {
        let cliente = d.join(nombre);
        std::fs::write(&cliente, texto).map_err(|x| x.to_string())?;
        let _ = std::fs::set_permissions(&cliente, std::fs::Permissions::from_mode(0o755));
    }
    let s = d.join("nucleo.sock");
    let _ = std::fs::remove_file(&s);
    let l = tokio::net::UnixListener::bind(&s).map_err(|x| x.to_string())?;
    // El agente corre con otro usuario (uid 1500): el socket tiene que poder abrirlo. La carpeta solo se monta en su contenedor.
    let _ = std::fs::set_permissions(&s, std::fs::Permissions::from_mode(0o666));
    let app = Router::new()
        .route("/equipos", get(sus_equipos))
        .route("/ssh", post(pedir_ssh))
        .route("/notas", get(buscar_notas).post(guardar_nota))
        .route("/notas/{id}", get(ver_nota))
        .route("/despliegues", get(sus_despliegues).post(desplegar))
        .route("/probar", post(probar))
        .route("/buscar", post(buscar))
        // Modelos y archivos de Multimedia viajan en base64 dentro del JSON (hasta 100 MB por trabajo).
        .route("/modelar", post(modelar).layer(axum::extract::DefaultBodyLimit::max(crate::herramientas::MAX_ENTRADA * 4 / 3 + 1024 * 1024)))
        .route("/multimedia", post(multimedia).layer(axum::extract::DefaultBodyLimit::max(crate::herramientas::MAX_ENTRADA * 4 / 3 + 1024 * 1024)))
        .merge(crate::vms_agentes::rutas())
        .merge(crate::docker_agentes::rutas())
        .with_state((e, agente));
    axum::serve(l, app.into_make_service()).await.map_err(|x| x.to_string())
}

pub(crate) type Agente = (Estado, i64);

async fn probar(State((e, agente)): State<Agente>, Json(p): Json<Value>) -> (StatusCode, Json<Value>) {
    let (c, v) = crate::complementos::probar_de_agente(&e, &nombre_agente(&e, agente), &p).await;
    (c, Json(v))
}

async fn buscar(State((e, agente)): State<Agente>, Json(p): Json<Value>) -> (StatusCode, Json<Value>) {
    let (c, v) = crate::herramientas::buscar_de_agente(&e, &nombre_agente(&e, agente), &p).await;
    (c, Json(v))
}

async fn modelar(State((e, agente)): State<Agente>, Json(p): Json<Value>) -> (StatusCode, Json<Value>) {
    let (c, v) = crate::herramientas::modelar_de_agente(&e, agente, &nombre_agente(&e, agente), &p).await;
    (c, Json(v))
}

async fn multimedia(State((e, agente)): State<Agente>, Json(p): Json<Value>) -> (StatusCode, Json<Value>) {
    let (c, v) = crate::herramientas::multimedia_de_agente(&e, &nombre_agente(&e, agente), &p).await;
    (c, Json(v))
}

async fn guardar_nota(State((e, agente)): State<Agente>, Json(p): Json<Value>) -> (StatusCode, Json<Value>) {
    let sala = con(&EN_TURNO, |m| m.get(&agente).copied());
    let (c, v) = crate::notas::guardar_de_agente(&e, agente, &nombre_agente(&e, agente), sala, &p);
    (c, Json(v))
}

#[derive(Deserialize)]
struct BuscarNotas {
    #[serde(default)]
    q: String,
}

async fn buscar_notas(State((e, _)): State<Agente>, axum::extract::Query(b): axum::extract::Query<BuscarNotas>) -> Json<Value> {
    Json(crate::notas::buscar_de_agente(&e, &b.q))
}

async fn ver_nota(State((e, _)): State<Agente>, axum::extract::Path(id): axum::extract::Path<i64>) -> (StatusCode, Json<Value>) {
    let (c, v) = crate::notas::ver_de_agente(&e, id);
    (c, Json(v))
}

pub(crate) fn nombre_agente(e: &Estado, id: i64) -> String {
    e.0.datos.c().query_row("SELECT nombre FROM agentes WHERE id=?1", [id], |r| r.get(0)).unwrap_or_else(|_| format!("agente {id}"))
}

async fn sus_equipos(State((e, agente)): State<Agente>) -> Json<Value> {
    let v: Vec<(i64, String)> = {
        let c = e.0.datos.c();
        let Ok(mut q) = c.prepare("SELECT id,nombre FROM equipos ORDER BY nombre") else { return Json(json!({ "equipos": [] })) };
        let v = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
        v
    };
    let equipos: Vec<Value> = v.into_iter().map(|(id, n)| {
            let t = tipos_en_ventana(agente, id);
            let nivel = nivel(&e, agente, id, "ssh");
            let carpetas = if t.contains(&crate::tipos_orden::ARCHIVOS) { con(&CARPETAS, |m| m.get(&(agente, id)).map(|c| c.iter().cloned().collect::<Vec<_>>().join(", "))) } else { None };
            let donde = carpetas.map(|c| format!(" (archivos solo en: {c})")).unwrap_or_default();
            if t.is_empty() { json!({ "nombre": n, "ssh": nivel }) } else { json!({ "nombre": n, "ssh": format!("{nivel}; 15 min aprobados para: {}{donde}", t.join(", ")), "ventana_tipos": t }) }
        }).collect();
    Json(json!({ "equipos": equipos }))
}

#[derive(Deserialize)]
struct Peticion {
    equipo: String,
    motivo: String,
    comandos: Vec<String>,
}

fn mal(m: &str) -> (StatusCode, Json<Value>) {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": m })))
}

async fn pedir_ssh(State((e, agente)): State<Agente>, Json(p): Json<Peticion>) -> (StatusCode, Json<Value>) {
    let motivo = p.motivo.trim().to_string();
    if motivo.is_empty() || motivo.chars().count() > 300 {
        return mal("Explica el motivo en una frase (hasta 300 caracteres)");
    }
    let comandos: Vec<String> = p.comandos.iter().map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect();
    if comandos.is_empty() || comandos.len() > MAX_COMANDOS || comandos.iter().any(|c| c.len() > 4000 || c.contains('\0')) {
        return mal("Entre 1 y 20 comandos, de hasta 4000 caracteres cada uno");
    }
    let Some((equipo, equipo_nombre)) = crate::equipos::por_nombre(&e, p.equipo.trim()) else {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": format!("No hay ningún equipo «{}». Mira cuáles hay con: crewdeck-ssh --equipos", p.equipo.trim()) })));
    };
    let agente_nombre = nombre_agente(&e, agente);
    let base = Registro { agente, agente_nombre: agente_nombre.clone(), equipo, equipo_nombre: equipo_nombre.clone(), motivo: motivo.clone(), comandos: comandos.clone() };
    let mut n = nivel(&e, agente, equipo, "ssh");
    let riesgos = peligros_de(&comandos);
    let tipos = crate::tipos_orden::tipos_de(&comandos);
    // Revisión externa, punto 6: fuera de un turno no se sabe quién lo pidió (un proceso que el agente dejó en segundo
    // plano, por ejemplo): ni «permitido» ni la ventana de 15 min, y pedir aprobación tampoco se puede sin sala.
    if n != "prohibido" && con(&EN_TURNO, |m| m.get(&agente).copied()).is_none() {
        return (StatusCode::CONFLICT, Json(json!({ "error": "Solo se puede usar durante un turno en una sala" })));
    }
    // «Prohibido» manda siempre: ni la ventana de 15 min lo abre (auditoría 2026-12).
    if n != "prohibido" {
        if !riesgos.is_empty() || turno_de_miembro(&e, agente) {
            // Lo peligroso, y lo que pide un miembro, siempre pasa por aprobación: ni «permitido» ni la ventana lo saltan.
            n = "pedir".into();
        } else if let Some(por) = ventana(agente, equipo, &tipos, &comandos) {
            if !tipos.contains(crate::tipos_orden::ARCHIVOS) || rutas_reales_dentro(&e, agente, equipo, &comandos).await {
                return ejecutar(&e, &base, "ventana", None, Some(por)).await;
            }
            // Un enlace lleva fuera de las carpetas aprobadas (o no se pudo comprobar): se vuelve a preguntar.
            n = "pedir".into();
        }
    }
    match n.as_str() {
        "permitido" => ejecutar(&e, &base, "permitido", None, None).await,
        "pedir" => {
            let Some(sala) = con(&EN_TURNO, |m| m.get(&agente).copied()) else {
                return (StatusCode::CONFLICT, Json(json!({ "error": "Solo se puede pedir durante un turno en una sala (la aprobación se pide ahí)" })));
            };
            let creada = crate::datos::ahora();
            let id = {
                let c = e.0.datos.c();
                if c.execute(
                    "INSERT INTO aprobaciones (agente,agente_nombre,equipo,equipo_nombre,sala,motivo,comandos,estado,creada,clase) VALUES (?1,?2,?3,?4,?5,?6,?7,'pendiente',?8,'ssh')",
                    params![agente, agente_nombre, equipo, equipo_nombre, sala, motivo, json!(comandos).to_string(), creada],
                )
                .is_err()
                {
                    return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "No se pudo guardar la petición" })));
                }
                c.last_insert_rowid()
            };
            let (tx, rx) = tokio::sync::oneshot::channel();
            con(&ESPERAS, |m| m.insert(id, tx));
            if !riesgos.is_empty() {
                let _ = e.0.datos.c().execute("UPDATE aprobaciones SET peligros=?1 WHERE id=?2", params![json!(riesgos).to_string(), id]);
            }
            // Los scripts que ejecuta: se leen ahora para mostrarlos y la aprobación queda atada a su huella.
            let guiones = leer_guiones(&e, equipo, &comandos).await;
            if !guiones.is_empty() {
                let _ = e.0.datos.c().execute("UPDATE aprobaciones SET guiones=?1 WHERE id=?2", params![json!(guiones).to_string(), id]);
            }
            let aviso = if riesgos.is_empty() { String::new() } else { format!(" (peligroso: {})", riesgos.join(", ")) };
            let origen = guardar_origen(&e.0.datos.c(), id, agente);
            let lista: Vec<&str> = tipos.iter().copied().collect();
            let con_guion = if guiones.is_empty() { String::new() } else { format!(" (ejecuta {}: revisa su contenido)", guiones.iter().filter_map(|g| g["ruta"].as_str()).collect::<Vec<_>>().join(", ")) };
            let texto = format!("{agente_nombre} solicita comandos SSH en {equipo_nombre}{origen}: {motivo}{aviso}{con_guion} [tipo: {}]", lista.join(", "));
            let mid = crate::chat::publicar_aprobacion(&e, sala, agente, &agente_nombre, &texto);
            let _ = e.0.datos.c().execute("UPDATE aprobaciones SET mensaje=?1 WHERE id=?2", params![mid, id]);
            emitir(&e, id);
            // Primero soltar la conexión: avisar_aprobacion vuelve a pedirla.
            let nueva = aprobacion(&e.0.datos.c(), id);
            if let Some(a) = nueva {
                crate::telegram::avisar_aprobacion(&e, &a);
            }
            match tokio::time::timeout(ESPERA_APROBACION, rx).await {
                Ok(Ok(d)) if d.aprobar => ejecutar_guiones(&e, &base, "aprobada", Some(id), Some(d.por), &guiones).await,
                Ok(Ok(d)) => {
                    registrar(&e, &base, "rechazada", Some(&d.por), Some(id), None, None, 0);
                    (StatusCode::OK, Json(json!({ "estado": "rechazado", "comentario": d.comentario })))
                }
                _ => {
                    con(&ESPERAS, |m| m.remove(&id));
                    let _ = e.0.datos.c().execute("UPDATE aprobaciones SET estado='caducada', decidido_en=?1 WHERE id=?2 AND estado='pendiente'", params![crate::datos::ahora(), id]);
                    emitir(&e, id);
                    registrar(&e, &base, "caducada", None, Some(id), None, None, 0);
                    (StatusCode::OK, Json(json!({ "estado": "caducado" })))
                }
            }
        }
        _ => {
            registrar(&e, &base, "prohibido", None, None, None, None, 0);
            (StatusCode::FORBIDDEN, Json(json!({ "estado": "prohibido", "error": format!("No tienes permiso para comandos SSH en {equipo_nombre}. Si lo necesitas, pídeselo al usuario en el chat.") })))
        }
    }
}

/// Pide una aprobación en la sala del turno (despliegues, X5) y espera. Ok(quién aprobó) o Err("rechazado"|"caducado"|"sin_turno").
/// Con `peligros`, aprobar exige escribir el nombre del equipo.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn pedir_aprobacion(e: &Estado, agente: i64, agente_nombre: &str, equipo: i64, equipo_nombre: &str, motivo: &str, comandos: Vec<String>, peligros: Vec<&'static str>, texto: &str) -> Result<String, &'static str> {
    pedir_aprobacion_clase(e, "despliegue", agente, agente_nombre, Some(equipo), equipo_nombre, motivo, comandos, peligros, texto, false).await
}

/// Igual, sin equipo (las máquinas virtuales, V5) y, con `pide_pin`, aprobar exige el PIN de aprobaciones también
/// en el panel (en Telegram y en Crewdeck Chat ya se pide siempre), y de una en una.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn pedir_aprobacion_con(e: &Estado, agente: i64, agente_nombre: &str, equipo: Option<i64>, equipo_nombre: &str, motivo: &str, comandos: Vec<String>, peligros: Vec<&'static str>, texto: &str, pide_pin: bool) -> Result<String, &'static str> {
    pedir_aprobacion_clase(e, "vm", agente, agente_nombre, equipo, equipo_nombre, motivo, comandos, peligros, texto, pide_pin).await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn pedir_aprobacion_clase(e: &Estado, clase: &str, agente: i64, agente_nombre: &str, equipo: Option<i64>, equipo_nombre: &str, motivo: &str, comandos: Vec<String>, peligros: Vec<&'static str>, texto: &str, pide_pin: bool) -> Result<String, &'static str> {
    let Some(sala) = con(&EN_TURNO, |m| m.get(&agente).copied()) else { return Err("sin_turno") };
    let id = {
        let c = e.0.datos.c();
        c.execute(
            "INSERT INTO aprobaciones (agente,agente_nombre,equipo,equipo_nombre,sala,motivo,comandos,estado,creada,pide_pin,clase) VALUES (?1,?2,?3,?4,?5,?6,?7,'pendiente',?8,?9,?10)",
            params![agente, agente_nombre, equipo, equipo_nombre, sala, motivo, json!(comandos).to_string(), crate::datos::ahora(), pide_pin, clase],
        )
        .map_err(|_| "error")?;
        c.last_insert_rowid()
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    con(&ESPERAS, |m| m.insert(id, tx));
    if !peligros.is_empty() {
        let _ = e.0.datos.c().execute("UPDATE aprobaciones SET peligros=?1 WHERE id=?2", params![json!(peligros).to_string(), id]);
    }
    let origen = guardar_origen(&e.0.datos.c(), id, agente);
    let texto = if origen.is_empty() { texto.to_string() } else { format!("{texto}{origen}") };
    let mid = crate::chat::publicar_aprobacion(e, sala, agente, agente_nombre, &texto);
    let _ = e.0.datos.c().execute("UPDATE aprobaciones SET mensaje=?1 WHERE id=?2", params![mid, id]);
    emitir(e, id);
    if let Some(a) = aprobacion(&e.0.datos.c(), id) {
        crate::telegram::avisar_aprobacion(e, &a);
    }
    match tokio::time::timeout(ESPERA_APROBACION, rx).await {
        Ok(Ok(d)) if d.aprobar => Ok(d.por),
        Ok(Ok(_)) => Err("rechazado"),
        _ => {
            con(&ESPERAS, |m| m.remove(&id));
            let _ = e.0.datos.c().execute("UPDATE aprobaciones SET estado='caducada', decidido_en=?1 WHERE id=?2 AND estado='pendiente'", params![crate::datos::ahora(), id]);
            emitir(e, id);
            Err("caducado")
        }
    }
}

async fn sus_despliegues(State((e, agente)): State<Agente>) -> Json<Value> {
    Json(crate::despliegues::del_agente(&e, agente))
}

async fn desplegar(State((e, agente)): State<Agente>, Json(p): Json<Value>) -> (StatusCode, Json<Value>) {
    let n = nombre_agente(&e, agente);
    let (c, v) = crate::despliegues::de_agente(&e, agente, &n, &p).await;
    (c, Json(v))
}

struct Registro {
    agente: i64,
    agente_nombre: String,
    equipo: i64,
    equipo_nombre: String,
    motivo: String,
    comandos: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
fn registrar(e: &Estado, r: &Registro, como: &str, por: Option<&str>, aprobacion: Option<i64>, resultados: Option<&Value>, codigo: Option<i32>, ms: u64) {
    let _ = e.0.datos.c().execute(
        "INSERT INTO ssh_historial (momento,agente,agente_nombre,equipo,equipo_nombre,motivo,comandos,como,aprobado_por,aprobacion,resultados,codigo,duracion_ms)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
        params![crate::datos::ahora(), r.agente, r.agente_nombre, r.equipo, r.equipo_nombre, r.motivo, json!(r.comandos).to_string(), como, por, aprobacion, resultados.map(|x| x.to_string()), codigo, ms as i64],
    );
    let que = match (como, codigo) {
        ("rechazada", _) => format!("rechazado por {}", por.unwrap_or("?")),
        ("caducada", _) => "sin respuesta a tiempo".to_string(),
        ("prohibido", _) => "prohibido: no se ejecutó".to_string(),
        (_, Some(0)) => format!("hecho ({}{})", como, por.map(|p| format!(", {p}")).unwrap_or_default()),
        (_, c) => format!("falló con código {} ({}{})", c.unwrap_or(-1), como, por.map(|p| format!(", {p}")).unwrap_or_default()),
    };
    let texto = format!("{} en {}: {} ({} comando{}) — {que}", r.agente_nombre, r.equipo_nombre, r.motivo, r.comandos.len(), if r.comandos.len() == 1 { "" } else { "s" });
    let enlace = match aprobacion {
        Some(a) => json!({ "equipo": r.equipo, "aprobacion": a }),
        None => json!({ "equipo": r.equipo }),
    };
    crate::bitacora::anotar(e, if aprobacion.is_some() { "aprobacion" } else { "agente" }, &texto, enlace);
}

/// Prefijos de tokens conocidos (GitHub, Anthropic/OpenAI, Slack, AWS, GitLab, Hugging Face, Google…).
const PREFIJOS_TOKEN: &[&str] = &["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_", "sk-ant-", "sk-proj-", "sk-", "xoxb-", "xoxp-", "xoxa-", "xapp-", "AKIA", "ASIA", "glpat-", "hf_", "AIza", "ya29.", "npm_", "pypi-", "dop_v1_", "SG."];

/// Revisión externa, punto 6: lo que devuelve una orden SSH pasa por aquí antes de llegar al agente (y al historial).
/// Tapa llaves privadas PEM, `PASSWORD=`/`token:`/`Authorization:`/`usuario:clave@` (como en los registros de Docker),
/// tokens con prefijo conocido y tokens de bots de Telegram. Devuelve el texto y cuántas cosas tapó.
pub(crate) fn ocultar_secretos(s: &str) -> (String, usize) {
    let mut out: Vec<String> = vec![];
    let mut n = 0;
    let mut en_llave = false;
    for l in s.split('\n') {
        if en_llave {
            if l.contains("-----END") {
                en_llave = false;
            }
            continue;
        }
        if l.contains("-----BEGIN") && l.contains("PRIVATE KEY") {
            out.push("[llave privada oculta por Crewdeck]".into());
            n += 1;
            en_llave = !l.contains("-----END");
            continue;
        }
        let mut t = crate::docker::tapar_claves(l);
        if t != l {
            n += 1;
        }
        // Palabra por palabra: tokens con prefijo conocido y los de bots de Telegram (123456789:AA…).
        let mut cambiada = false;
        let partes: Vec<String> = t
            .split_inclusive(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '=' | ',' | ';' | '(' | ')' | '<' | '>' | '`'))
            .map(|w| {
                let (cuerpo, sep) = match w.char_indices().last() {
                    Some((i, c)) if c.is_whitespace() || matches!(c, '"' | '\'' | '=' | ',' | ';' | '(' | ')' | '<' | '>' | '`') => (&w[..i], &w[i..]),
                    _ => (w, ""),
                };
                let largo = cuerpo.len() >= 20 && cuerpo.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '+' | ':'));
                let con_prefijo = largo && PREFIJOS_TOKEN.iter().any(|p| cuerpo.starts_with(p));
                let telegram = cuerpo.split_once(':').is_some_and(|(a, b)| (8..=12).contains(&a.len()) && a.chars().all(|c| c.is_ascii_digit()) && b.len() >= 30 && b.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'));
                if con_prefijo || telegram {
                    cambiada = true;
                    format!("[oculto]{sep}")
                } else {
                    w.to_string()
                }
            })
            .collect();
        if cambiada {
            n += 1;
            t = partes.concat();
        }
        out.push(t);
    }
    (out.join("\n"), n)
}

/// La salida de una orden para el agente: sin secretos y recortada.
fn salida_limpia(s: &str) -> String {
    let (t, n) = ocultar_secretos(s);
    let t = recortar(&t);
    if n == 0 { t } else { format!("{t}\n[Crewdeck ocultó {n} posible(s) secreto(s) de esta salida]") }
}

fn recortar(s: &str) -> String {
    if s.len() <= MAX_SALIDA {
        return s.to_string();
    }
    let mut i = s.len() - MAX_SALIDA;
    while !s.is_char_boundary(i) {
        i += 1;
    }
    format!("[… se omitieron {} bytes del principio]\n{}", i, &s[i..])
}

/// Ejecuta los comandos en orden; se para en el primero que falle.
async fn ejecutar(e: &Estado, r: &Registro, como: &str, aprobacion: Option<i64>, por: Option<String>) -> (StatusCode, Json<Value>) {
    ejecutar_guiones(e, r, como, aprobacion, por, &[]).await
}

// ---------- Scripts atados a su huella (revisión externa, punto 2) ----------

/// Código de salida cuando un script cambió después de aprobarse.
const CAMBIADO: i32 = 97;
const MAX_GUION: usize = 64 * 1024;

fn citar(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// La ruta para el shell del equipo: `~/x` → `"$HOME"/'x'`; lo demás, entre comillas simples.
pub(crate) fn ruta_remota(r: &str) -> String {
    if r == "~" {
        return "\"$HOME\"".into();
    }
    match r.strip_prefix("~/") {
        Some(resto) => format!("\"$HOME\"/{}", citar(resto)),
        None => citar(r),
    }
}

/// Lee en el equipo cada script que ejecutan los comandos: huella (sha256 del archivo entero), tamaño y los
/// primeros 64 KiB para mostrarlos. Estado: «leido», «ausente» (se crea en la misma petición o no existe), «ilegible»
/// (sin permiso o no es un archivo: no se puede atar) o «error».
async fn leer_guiones(e: &Estado, equipo: i64, comandos: &[String]) -> Vec<Value> {
    let mut v: Vec<Value> = vec![];
    for c in comandos {
        for ruta in crate::tipos_orden::guiones(c) {
            if v.len() >= 5 || v.iter().any(|g| g["ruta"] == ruta.as_str()) {
                continue;
            }
            let orden = format!(
                "f={}; if [ ! -e \"$f\" ]; then echo CREWDECK-AUSENTE; elif [ ! -f \"$f\" ] || [ ! -r \"$f\" ]; then echo CREWDECK-ILEGIBLE; else printf 'CREWDECK-HUELLA %s %s\\n' \"$(sha256sum < \"$f\" | cut -c1-64)\" \"$(wc -c < \"$f\")\"; head -c {MAX_GUION} < \"$f\"; fi",
                ruta_remota(&ruta)
            );
            let (codigo, salida) = crate::equipos::ejecutar(e, equipo, &orden, 30).await;
            v.push(interpretar_guion(&ruta, codigo, &salida));
        }
    }
    v
}

fn interpretar_guion(ruta: &str, codigo: i32, salida: &str) -> Value {
    let (primera, resto) = salida.split_once('\n').unwrap_or((salida, ""));
    if codigo != 0 {
        return json!({ "ruta": ruta, "estado": "error", "error": salida.chars().take(300).collect::<String>() });
    }
    match primera.trim_end() {
        "CREWDECK-AUSENTE" => json!({ "ruta": ruta, "estado": "ausente" }),
        "CREWDECK-ILEGIBLE" => json!({ "ruta": ruta, "estado": "ilegible" }),
        l => {
            let mut p = l.split(' ');
            let (Some("CREWDECK-HUELLA"), Some(h), Some(t)) = (p.next(), p.next(), p.next()) else {
                return json!({ "ruta": ruta, "estado": "error", "error": "respuesta inesperada" });
            };
            if h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
                return json!({ "ruta": ruta, "estado": "error", "error": "no se pudo calcular la huella (¿falta sha256sum?)" });
            }
            let tamano: u64 = t.trim().parse().unwrap_or(0);
            json!({ "ruta": ruta, "estado": "leido", "sha256": h, "tamano": tamano, "contenido": resto, "recortado": tamano as usize > MAX_GUION })
        }
    }
}

/// Lo que se antepone a un comando para que no se ejecute si alguno de sus scripts cambió desde la aprobación.
/// Va en la misma conexión que el comando: entre la comprobación y la ejecución no pasa casi nada.
fn comprobacion(comando: &str, guiones: &[Value]) -> String {
    let mut pre = String::new();
    for ruta in crate::tipos_orden::guiones(comando) {
        let Some(g) = guiones.iter().find(|g| g["ruta"] == ruta.as_str() && g["estado"] == "leido") else { continue };
        let h = g["sha256"].as_str().unwrap_or("");
        let r = ruta_remota(&ruta);
        let aviso = citar(&format!("Crewdeck: {ruta} cambió después de aprobarse; no se ejecuta. Pide la aprobación otra vez."));
        pre.push_str(&format!("[ \"$(sha256sum < {r} 2>/dev/null | cut -c1-64)\" = {h} ] || {{ echo {aviso} >&2; exit {CAMBIADO}; }}; "));
    }
    pre
}

/// Antes de toda la tanda: los «ausentes» siguen sin existir (si alguien los creó mientras se esperaba, no es lo que
/// se aprobó; un comando anterior de la misma tanda sí puede crearlos).
fn comprobacion_ausentes(guiones: &[Value]) -> Option<String> {
    let v: Vec<String> = guiones
        .iter()
        .filter(|g| g["estado"] == "ausente")
        .filter_map(|g| g["ruta"].as_str())
        .map(|r| format!("[ ! -e {} ] || {{ echo {} >&2; exit {CAMBIADO}; }}", ruta_remota(r), citar(&format!("Crewdeck: {r} apareció después de pedir la aprobación; no se ejecuta. Pide la aprobación otra vez."))))
        .collect();
    (!v.is_empty()).then(|| v.join("; "))
}

async fn ejecutar_guiones(e: &Estado, r: &Registro, como: &str, aprobacion: Option<i64>, por: Option<String>, guiones: &[Value]) -> (StatusCode, Json<Value>) {
    let inicio = Instant::now();
    let mut resultados = vec![];
    let mut ultimo = 0;
    if let Some(pre) = comprobacion_ausentes(guiones) {
        let (codigo, salida) = crate::equipos::ejecutar(e, r.equipo, &pre, SEGUNDOS_COMANDO).await;
        if codigo != 0 {
            resultados.push(json!({ "comando": "(comprobación de Crewdeck)", "codigo": codigo, "salida": salida_limpia(&salida) }));
            ultimo = codigo;
        }
    }
    for c in &r.comandos {
        if ultimo != 0 {
            break;
        }
        let real = format!("{}{c}", comprobacion(c, guiones));
        let (codigo, salida) = crate::equipos::ejecutar(e, r.equipo, &real, SEGUNDOS_COMANDO).await;
        resultados.push(json!({ "comando": c, "codigo": codigo, "salida": salida_limpia(&salida) }));
        ultimo = codigo;
        if codigo != 0 {
            break;
        }
    }
    let res = json!(resultados);
    registrar(e, r, como, por.as_deref(), aprobacion, Some(&res), Some(ultimo), inicio.elapsed().as_millis() as u64);
    if let Some(id) = aprobacion {
        let _ = e.0.datos.c().execute("UPDATE aprobaciones SET codigo=?1 WHERE id=?2", params![ultimo, id]);
        emitir(e, id);
    }
    (StatusCode::OK, Json(json!({ "estado": "hecho", "codigo": ultimo, "resultados": resultados })))
}

// ---------- Aprobaciones (personas) ----------

fn fila_aprobacion(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    let comandos: String = r.get(8)?;
    Ok(json!({
        "id": r.get::<_, i64>(0)?, "agente": { "id": r.get::<_, Option<i64>>(1)?, "nombre": r.get::<_, String>(2)? },
        "equipo": { "id": r.get::<_, Option<i64>>(3)?, "nombre": r.get::<_, String>(4)? }, "sala": r.get::<_, Option<i64>>(5)?,
        "mensaje": r.get::<_, Option<i64>>(6)?, "motivo": r.get::<_, String>(7)?, "comandos": serde_json::from_str::<Value>(&comandos).unwrap_or(json!([])),
        "estado": r.get::<_, String>(9)?, "comentario": r.get::<_, Option<String>>(10)?, "decidido_por": r.get::<_, Option<String>>(11)?,
        "decidido_en": r.get::<_, Option<i64>>(12)?, "codigo": r.get::<_, Option<i64>>(13)?, "creada": r.get::<_, i64>(14)?,
        "peligros": r.get::<_, Option<String>>(15)?.and_then(|p| serde_json::from_str::<Value>(&p).ok()).unwrap_or(json!([])),
        "pide_pin": r.get::<_, Option<bool>>(16)?.unwrap_or(false),
        // Las de antes de la columna eran de SSH o de despliegues: sin clase no se ofrecen los 15 min.
        "clase": r.get::<_, Option<String>>(17)?,
        "guiones": r.get::<_, Option<String>>(18)?.and_then(|p| serde_json::from_str::<Value>(&p).ok()).unwrap_or(json!([])),
        "origen": r.get::<_, Option<String>>(19)?.and_then(|p| serde_json::from_str::<Value>(&p).ok()),
    }))
    .map(|mut v| {
        // «Aprobar 15 min» por tipo de orden: los tipos salen de los comandos que se aprueban.
        let comandos: Vec<String> = v["comandos"].as_array().map(|a| a.iter().filter_map(|c| c.as_str().map(String::from)).collect()).unwrap_or_default();
        let tipos = crate::tipos_orden::tipos_de(&comandos);
        let carpetas = if tipos.contains(crate::tipos_orden::ARCHIVOS) { crate::tipos_orden::carpetas(&comandos) } else { None };
        let mut cubre: Vec<&str> = tipos.iter().copied().filter(|t| *t != crate::tipos_orden::ARCHIVOS || carpetas.is_some()).collect();
        let quince = v["clase"] == "ssh" && !pide_pin(&v) && !es_peligrosa(&v) && crate::tipos_orden::con_ventana(&tipos) && !cubre.is_empty();
        if !quince {
            cubre.clear();
        }
        let lista: Vec<&str> = tipos.into_iter().collect();
        v["tipos"] = json!(lista);
        v["quince"] = json!(quince);
        v["quince_tipos"] = json!(cubre);
        v["quince_carpetas"] = json!(carpetas.filter(|_| quince).map(|c| c.into_iter().collect::<Vec<_>>()).unwrap_or_default());
        v
    })
}
const COLS: &str = "id,agente,agente_nombre,equipo,equipo_nombre,sala,mensaje,motivo,comandos,estado,comentario,decidido_por,decidido_en,codigo,creada,peligros,pide_pin,clase,guiones,origen";

fn aprobacion(c: &rusqlite::Connection, id: i64) -> Option<Value> {
    c.query_row(&format!("SELECT {COLS} FROM aprobaciones WHERE id=?1"), [id], fila_aprobacion).optional().ok().flatten()
}

/// Para el chat: la aprobación que va en un mensaje de tipo «aprobacion».
pub fn de_mensaje(c: &rusqlite::Connection, mensaje: i64) -> Option<Value> {
    c.query_row(&format!("SELECT {COLS} FROM aprobaciones WHERE mensaje=?1"), [mensaje], fila_aprobacion).optional().ok().flatten()
}

/// Avisa a la sala de que cambió una aprobación (evento «aprobacion»).
fn emitir(e: &Estado, id: i64) {
    let a = aprobacion(&e.0.datos.c(), id);
    if let Some(a) = a {
        if let Some(s) = a["sala"].as_i64() {
            e.0.chat.emitir(s, "aprobacion", &a);
        }
    }
}

#[derive(Deserialize)]
pub struct Filtro {
    #[serde(default)]
    pendientes: bool,
}

pub async fn lista(State(e): State<Estado>, h: HeaderMap, Query(f): Query<Filtro>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let c = e.0.datos.c();
    let sql = format!("SELECT {COLS} FROM aprobaciones {} ORDER BY id DESC LIMIT 200", if f.pendientes { "WHERE estado='pendiente'" } else { "" });
    let mut q = c.prepare(&sql).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer"))?;
    let v: Vec<Value> = q.query_map([], fila_aprobacion).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
    Ok(Json(json!({ "aprobaciones": v })))
}

#[derive(Deserialize)]
pub struct Respuesta {
    decision: String,
    #[serde(default)]
    comentario: String,
    /// Lo peligroso: el nombre del equipo, escrito a mano.
    #[serde(default)]
    confirmar: String,
    /// Por el dominio de Crewdeck Chat: el PIN de aprobaciones.
    #[serde(default)]
    pin: String,
}

pub async fn responder(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Respuesta>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    // Por el dominio del chat (encargo 52): aprobar pide el PIN, y lo peligroso se aprueba en el panel o por Telegram.
    if p.decision != "rechazar" && crate::chat_app::por_chat(&e, &h) {
        crate::chat_app::exigir_pin(&e, dir.ip(), yo.id, &p.pin)?;
        if aprobacion(&e.0.datos.c(), id).is_some_and(|a| es_peligrosa(&a)) {
            return Err(Error(StatusCode::FORBIDDEN, "Es peligroso: se aprueba en el panel o por Telegram".into(), Some(json!({ "motivo": "peligrosa" }))));
        }
        return decidir(&e, id, &p.decision, &p.comentario, "", &format!("{} (Crewdeck Chat)", yo.usuario)).map(Json);
    }
    // Crear o borrar una máquina virtual (V5): el PIN también en el panel.
    if p.decision != "rechazar" && aprobacion(&e.0.datos.c(), id).is_some_and(|a| pide_pin(&a)) {
        crate::chat_app::exigir_pin(&e, dir.ip(), yo.id, &p.pin)?;
    }
    decidir(&e, id, &p.decision, &p.comentario, &p.confirmar, &yo.usuario).map(Json)
}

/// Responde una aprobación (desde la web o desde Telegram). `decision`: aprobar, aprobar_15 o rechazar.
pub(crate) fn decidir(e: &Estado, id: i64, decision: &str, comentario: &str, confirmar: &str, por: &str) -> R<Value> {
    let (aprobar, quince) = match decision {
        "aprobar" => (true, false),
        "aprobar_15" => (true, true),
        "rechazar" => (false, false),
        _ => return Err(error(StatusCode::BAD_REQUEST, "La decisión debe ser aprobar, aprobar_15 o rechazar")),
    };
    let comentario = comentario.trim().chars().take(500).collect::<String>();
    let a = aprobacion(&e.0.datos.c(), id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa petición no existe"))?;
    if a["estado"] != "pendiente" {
        return Err(error(StatusCode::CONFLICT, "Esa petición ya se respondió o caducó"));
    }
    // Solo una petición SSH abre la ventana de SSH de 15 min: aprobar un despliegue o una VM no da shell libre.
    if quince && (pide_pin(&a) || a["clase"] != "ssh") {
        return Err(error(StatusCode::BAD_REQUEST, "Esto se aprueba de una en una (sin los 15 min)"));
    }
    if quince && !es_peligrosa(&a) && a["quince"] != true {
        return Err(error(StatusCode::BAD_REQUEST, "Hay órdenes de tipo «otro», «energia» o «sensible» (Crewdeck no puede acotarlas o tocan llaves, cron o el arranque): se aprueban de una en una, sin los 15 min"));
    }
    if aprobar && es_peligrosa(&a) {
        if quince {
            return Err(error(StatusCode::BAD_REQUEST, "Lo peligroso se aprueba de una en una (sin los 15 min)"));
        }
        let equipo = a["equipo"]["nombre"].as_str().unwrap_or("");
        if !confirmar.trim().eq_ignore_ascii_case(equipo) {
            return Err(error(StatusCode::PRECONDITION_REQUIRED, &format!("Es peligroso: para aprobarlo, escribe el nombre del equipo ({equipo})")));
        }
    }
    let Some(tx) = con(&ESPERAS, |m| m.remove(&id)) else {
        // El agente ya no espera (p. ej. se reinició Crewdeck).
        let _ = e.0.datos.c().execute("UPDATE aprobaciones SET estado='caducada', decidido_en=?1 WHERE id=?2 AND estado='pendiente'", params![crate::datos::ahora(), id]);
        emitir(e, id);
        return Err(error(StatusCode::GONE, "El agente ya no está esperando esta respuesta"));
    };
    let estado = if !aprobar { "rechazada" } else if quince { "aprobada_15" } else { "aprobada" };
    let _ = e.0.datos.c().execute(
        "UPDATE aprobaciones SET estado=?1, comentario=?2, decidido_por=?3, decidido_en=?4 WHERE id=?5",
        params![estado, (!comentario.is_empty()).then_some(&comentario), por, crate::datos::ahora(), id],
    );
    if quince {
        if let (Some(ag), Some(eq)) = (a["agente"]["id"].as_i64(), a["equipo"]["id"].as_i64()) {
            // Solo los tipos de lo que se aprobó: 15 min de «servicios» no dejan tocar archivos ni apagar.
            let comandos: Vec<String> = a["comandos"].as_array().map(|v| v.iter().filter_map(|c| c.as_str().map(String::from)).collect()).unwrap_or_default();
            let mut tipos = crate::tipos_orden::tipos_de(&comandos);
            // «archivos» vale solo en sus carpetas; si no se pueden saber, la ventana no lo cubre.
            match crate::tipos_orden::carpetas(&comandos) {
                Some(c) if tipos.contains(crate::tipos_orden::ARCHIVOS) => {
                    con(&CARPETAS, |m| m.insert((ag, eq), c));
                }
                _ => {
                    tipos.remove(crate::tipos_orden::ARCHIVOS);
                }
            }
            con(&VENTANAS, |m| {
                for t in tipos {
                    m.insert((ag, eq, t), (Instant::now() + VENTANA, por.to_string()));
                }
            });
        }
    }
    let _ = tx.send(Decision { aprobar, comentario: (!comentario.is_empty()).then_some(comentario), por: por.to_string() });
    emitir(e, id);
    Ok(aprobacion(&e.0.datos.c(), id).unwrap_or(json!({ "id": id })))
}

pub(crate) fn pide_pin(a: &Value) -> bool {
    a["pide_pin"] == true
}

pub(crate) fn es_peligrosa(a: &Value) -> bool {
    a["peligros"].as_array().is_some_and(|v| !v.is_empty())
}

/// Ejecuta algún script cuyo contenido hay que revisar (solo se puede ver, y aprobar, en la web).
pub(crate) fn con_guion(a: &Value) -> bool {
    a["guiones"].as_array().is_some_and(|v| v.iter().any(|g| g["estado"] == "leido" || g["estado"] == "ilegible"))
}

/// Una aprobación por su id (para Telegram).
pub(crate) fn ver(e: &Estado, id: i64) -> Option<Value> {
    aprobacion(&e.0.datos.c(), id)
}

/// Al arrancar: lo que quedó pendiente de antes ya no lo espera nadie.
pub fn caducar_viejas(e: &Estado) {
    let _ = e.0.datos.c().execute("UPDATE aprobaciones SET estado='caducada', decidido_en=?1 WHERE estado='pendiente'", [crate::datos::ahora()]);
}

// ---------- Permisos (personas) ----------

pub async fn permisos(State(e): State<Estado>, h: HeaderMap, Path(equipo): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let agentes: Vec<(i64, String)> = {
        let c = e.0.datos.c();
        c.query_row("SELECT 1 FROM equipos WHERE id=?1", [equipo], |_| Ok(())).map_err(|_| error(StatusCode::NOT_FOUND, "Ese equipo no existe"))?;
        let mut q = c.prepare("SELECT id,nombre FROM agentes ORDER BY id").map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer"))?;
        let v = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
        v
    };
    let v: Vec<Value> = agentes.into_iter().map(|(id, n)| {
        let t = tipos_en_ventana(id, equipo);
        json!({ "id": id, "nombre": n, "ssh": nivel(&e, id, equipo, "ssh"), "ventana": !t.is_empty(), "ventana_tipos": t })
    }).collect();
    Ok(Json(json!({ "agentes": v, "niveles": NIVELES, "acciones": ACCIONES })))
}

#[derive(Deserialize)]
pub struct CambioPermiso {
    agente: i64,
    #[serde(default = "accion_ssh")]
    accion: String,
    nivel: String,
}
fn accion_ssh() -> String {
    "ssh".into()
}

pub async fn cambiar_permiso(State(e): State<Estado>, h: HeaderMap, Path(equipo): Path<i64>, Json(p): Json<CambioPermiso>) -> R<Json<Value>> {
    admin(&e, &h)?;
    if !ACCIONES.contains(&p.accion.as_str()) || !NIVELES.contains(&p.nivel.as_str()) {
        return Err(error(StatusCode::BAD_REQUEST, "Acción o nivel no válidos (niveles: prohibido, pedir, permitido)"));
    }
    let c = e.0.datos.c();
    c.query_row("SELECT 1 FROM equipos WHERE id=?1", [equipo], |_| Ok(())).map_err(|_| error(StatusCode::NOT_FOUND, "Ese equipo no existe"))?;
    c.query_row("SELECT 1 FROM agentes WHERE id=?1", [p.agente], |_| Ok(())).map_err(|_| error(StatusCode::NOT_FOUND, "Ese agente no existe"))?;
    c.execute(
        "INSERT INTO equipo_permisos (agente,equipo,accion,nivel) VALUES (?1,?2,?3,?4) ON CONFLICT(agente,equipo,accion) DO UPDATE SET nivel=excluded.nivel",
        params![p.agente, equipo, p.accion, p.nivel],
    )
    .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    drop(c);
    // Bajar el permiso cierra también la ventana de 15 min.
    if p.nivel != "permitido" {
        con(&VENTANAS, |m| m.retain(|k, _| !(k.0 == p.agente && k.1 == equipo)));
        con(&CARPETAS, |m| m.remove(&(p.agente, equipo)));
    }
    Ok(Json(json!({ "agente": p.agente, "equipo": equipo, "accion": p.accion, "nivel": p.nivel })))
}

// ---------- Historial ----------

#[derive(Deserialize)]
pub struct FiltroHistorial {
    equipo: Option<i64>,
    agente: Option<i64>,
    limite: Option<i64>,
    antes: Option<i64>,
}

pub async fn historial(State(e): State<Estado>, h: HeaderMap, Query(f): Query<FiltroHistorial>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let c = e.0.datos.c();
    let mut q = c
        .prepare(
            "SELECT id,momento,agente,agente_nombre,equipo,equipo_nombre,motivo,comandos,como,aprobado_por,aprobacion,resultados,codigo,duracion_ms FROM ssh_historial
             WHERE (?1 IS NULL OR equipo=?1) AND (?2 IS NULL OR agente=?2) AND (?3 IS NULL OR id<?3) ORDER BY id DESC LIMIT ?4",
        )
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer"))?;
    let v: Vec<Value> = q
        .query_map(params![f.equipo, f.agente, f.antes, f.limite.unwrap_or(100).clamp(1, 500)], |r| {
            let comandos: String = r.get(7)?;
            let res: Option<String> = r.get(11)?;
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "momento": r.get::<_, i64>(1)?, "agente": { "id": r.get::<_, Option<i64>>(2)?, "nombre": r.get::<_, String>(3)? },
                "equipo": { "id": r.get::<_, Option<i64>>(4)?, "nombre": r.get::<_, String>(5)? }, "motivo": r.get::<_, String>(6)?,
                "comandos": serde_json::from_str::<Value>(&comandos).unwrap_or(json!([])), "como": r.get::<_, String>(8)?,
                "aprobado_por": r.get::<_, Option<String>>(9)?, "aprobacion": r.get::<_, Option<i64>>(10)?,
                "resultados": res.and_then(|s| serde_json::from_str::<Value>(&s).ok()), "codigo": r.get::<_, Option<i64>>(12)?, "duracion_ms": r.get::<_, Option<i64>>(13)?,
            }))
        })
        .map(|f| f.filter_map(Result::ok).collect())
        .unwrap_or_default();
    Ok(Json(json!({ "historial": v })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    /// Segunda auditoría: un miembro escribe y enseguida un administrador; el turno sigue contando como de miembro.
    /// Revisión externa (baja): con más de 5 scripts no se ven todos al aprobar, así que siempre se pide.
    #[test]
    fn demasiados_scripts() {
        let seis = "bash a.sh; bash b.sh; bash c.sh; bash d.sh; bash e.sh; bash f.sh".to_string();
        assert!(peligros_de(&[seis.clone()]).iter().any(|p| p.contains("5 scripts")), "{:?}", crate::tipos_orden::guiones(&seis));
        assert!(peligros_de(&["bash a.sh; bash b.sh".into()]).is_empty());
    }

    /// Revisión externa, punto 9: lo que faltaba en la lista de peligros.
    #[test]
    fn peligros_que_faltaban() {
        for c in ["rm -r /srv/datos", "sudo rm -R ~/x", "rm --recursive x", "cryptsetup luksFormat /dev/sdb", "lvremove -y vg/datos", "vgremove vg",
                  "zpool destroy tanque", "zfs destroy -r tanque/x", "mdadm --zero-superblock /dev/sdb", "python3 -c 'import os'", "perl -e 'unlink q(x)'", "node -e 'x'"] {
            assert!(!peligros(c).is_empty(), "{c}");
        }
        for c in ["rm archivo.txt", "rm -f x.log", "python3 script.py", "zpool status", "cryptsetup status x", "mdadm --detail /dev/md0"] {
            assert!(peligros(c).is_empty(), "{c}: {:?}", peligros(c));
        }
    }

    #[test]
    fn turno_de_miembro_con_carrera() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE usuarios (id INTEGER PRIMARY KEY, rol TEXT);
             CREATE TABLE mensajes (id INTEGER PRIMARY KEY, sala INTEGER, de_tipo TEXT, de_id INTEGER);
             CREATE TABLE sala_agente (sala INTEGER, agente INTEGER, visto INTEGER NOT NULL DEFAULT 0);
             INSERT INTO usuarios VALUES (1,'administrador'),(2,'miembro');
             INSERT INTO sala_agente VALUES (7,3,10);
             INSERT INTO mensajes VALUES (5,7,'usuario',2),(10,7,'agente',3),(11,7,'usuario',1);",
        )
        .unwrap();
        assert!(!miembro_en_turno(&c, 7, 3), "lo nuevo es solo del administrador");
        c.execute_batch("INSERT INTO mensajes VALUES (12,7,'usuario',2),(13,7,'usuario',1);").unwrap();
        assert!(miembro_en_turno(&c, 7, 3), "un miembro escribió en este turno, aunque el último sea del admin");
        c.execute("UPDATE sala_agente SET visto=13", []).unwrap();
        assert!(!miembro_en_turno(&c, 7, 3));
        c.execute_batch("INSERT INTO mensajes VALUES (14,7,'usuario',99);").unwrap();
        assert!(miembro_en_turno(&c, 7, 3), "una cuenta borrada cuenta como miembro");
    }

    #[test]
    fn peligroso() {
        for c in ["sudo shutdown -h now", "systemctl reboot", "reboot", "sudo poweroff", "rm -rf /srv/x", "rm -fr x", "rm -r -f x", "docker volume rm datos",
                  "docker compose down -v", "docker system prune -a --volumes", "mkfs.ext4 /dev/sdb1", "sudo wipefs -a /dev/sdb", "dd if=x of=/dev/sda", "echo x > /dev/sda",
                  "cd /x && sudo reboot", "(halt)", "/sbin/reboot", "sudo /usr/sbin/poweroff", "r''eboot", "\\reboot", "env reboot", "busybox reboot",
                  "systemctl kexec", "echo b > /proc/sysrq-trigger", "find / -delete", "shred /dev/sda", "bash -c \"$(echo cmVib290|base64 -d)\"",
                  "/bin/rm -rf /x", "sudo \"rm\" -rf x", "eval $X", "systemctl start reboot.target", "systemctl start poweroff.target"] {
            assert!(!peligros(c).is_empty(), "{c}");
        }
        for c in ["docker restart mooi", "uptime", "rm archivo.txt", "ls -rf", "docker ps", "cat /etc/hostname", "echo reboot-pendiente", "systemctl status x", "dd if=/dev/zero of=/tmp/x"] {
            assert!(peligros(c).is_empty(), "{c}");
        }
        assert_eq!(peligros_de(&["reboot".into(), "sudo reboot".into()]), vec!["reinicia el equipo".to_string()]);
    }

    #[test]
    fn secretos_tapados() {
        let (t, n) = ocultar_secretos("DB_PASSWORD=hunter2\nAPI: ghp_abcdefghijklmnopqrstuvwxyz0123\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaA\nxyz\n-----END OPENSSH PRIVATE KEY-----\nbot 1234567890:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsawQ listo\nAuthorization: Bearer abc.def\nnormal");
        assert!(!t.contains("hunter2") && !t.contains("ghp_abc") && !t.contains("b3BlbnNzaA") && !t.contains("AAHdq") && !t.contains("abc.def"), "{t}");
        assert!(t.contains("[llave privada oculta por Crewdeck]") && t.ends_with("normal") && t.contains(" listo"), "{t}");
        assert_eq!(n, 5);
        assert_eq!(ocultar_secretos("uptime 12:30 up 3 days, load 0.1").1, 0);
        assert_eq!(ocultar_secretos("commit 3dfdec7a1b2c3d4e5f60718293a4b5c6d7e8f901").1, 0, "un hash de git no es un token");
        assert!(salida_limpia("token=x1").contains("ocultó 1"));
    }

    #[test]
    fn origen_de_la_peticion() {
        assert!(frase_origen("agente", "Pixel").contains("agente Pixel, no tuyo"));
        assert_eq!(frase_origen("usuario", "lucas"), " (a raíz de un mensaje de lucas)");
        assert_eq!(frase_origen("sistema", "Crewdeck"), "");
        poner_origen(991, Some(("agente".into(), "Pixel".into())));
        assert!(con(&ORIGEN, |m| m.contains_key(&991)));
        en_turno(991, None);
        assert!(!con(&ORIGEN, |m| m.contains_key(&991)), "al acabar el turno se olvida");
    }

    #[test]
    fn guiones_atados_a_su_huella() {
        assert_eq!(ruta_remota("~/x y.sh"), "\"$HOME\"/'x y.sh'");
        assert_eq!(ruta_remota("/o'k.sh"), "'/o'\\''k.sh'");
        let h = "a".repeat(64);
        let g = interpretar_guion("d.sh", 0, &format!("CREWDECK-HUELLA {h} 12\necho hola\n"));
        assert_eq!((g["estado"].as_str(), g["sha256"].as_str(), g["contenido"].as_str(), g["recortado"].as_bool()), (Some("leido"), Some(h.as_str()), Some("echo hola\n"), Some(false)));
        assert_eq!(interpretar_guion("d.sh", 0, "CREWDECK-AUSENTE\n")["estado"], "ausente");
        assert_eq!(interpretar_guion("d.sh", 0, "CREWDECK-HUELLA zz 3\n")["estado"], "error");
        assert_eq!(interpretar_guion("d.sh", 0, &format!("CREWDECK-HUELLA {h} 70000\n"))["recortado"], true);
        let gs = vec![g, json!({ "ruta": "nuevo.sh", "estado": "ausente" })];
        let pre = comprobacion("sudo bash d.sh --ya", &gs);
        assert!(pre.contains(&format!("= {h} ]")) && pre.contains("exit 97") && pre.contains("sha256sum < 'd.sh'"), "{pre}");
        assert_eq!(comprobacion("ls", &gs), "");
        assert_eq!(comprobacion("bash nuevo.sh", &gs), "", "los ausentes se comprueban antes de la tanda");
        assert!(comprobacion_ausentes(&gs).unwrap().starts_with("[ ! -e 'nuevo.sh' ]"));
    }

    #[test]
    fn recorta_por_el_principio() {
        let s = "a".repeat(MAX_SALIDA + 10) + "fin";
        let r = recortar(&s);
        assert!(r.starts_with("[… se omitieron 13 bytes") && r.ends_with("fin"));
        assert_eq!(recortar("corto"), "corto");
        let u = "ñ".repeat(MAX_SALIDA);
        assert!(recortar(&u).ends_with('ñ'));
    }
}
