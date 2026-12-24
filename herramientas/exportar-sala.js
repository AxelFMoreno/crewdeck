#!/usr/bin/env node
// Lleva los chats de la Sala de casa a Crewdeck: importa mensajes.jsonl (una sala por canal) y sube los adjuntos.
//   node herramientas/exportar-sala.js <carpeta sala-datos> <url de Crewdeck> [--nombre "Sala"] [--revisar]
// --revisar: solo cuenta lo que se llevaría, sin conectarse a Crewdeck.
// Pide usuario, contraseña (oculta) y, si hace falta, el código de verificación. Nunca los guarda ni los muestra.
'use strict';
const fs = require('fs');
const path = require('path');
const readline = require('readline');

const CANALES = { modelos: 'Modelos 3D' };
const MAX_ENVIO = 95 * 1024 * 1024;
// Un id de adjunto es un nombre de archivo dentro de archivos/: nada de rutas («../», «/»), para no subir otro archivo.
const idValido = (id) => typeof id === 'string' && /^[A-Za-z0-9_-][A-Za-z0-9._-]{0,200}$/.test(id);

function uso() {
  console.error('Uso: node exportar-sala.js <carpeta sala-datos> <url de Crewdeck> [--nombre "Sala"] [--revisar]');
  process.exit(2);
}

function leerArgs() {
  const a = process.argv.slice(2);
  const o = { nombre: 'Sala', revisar: false, pos: [] };
  for (let i = 0; i < a.length; i++) {
    if (a[i] === '--nombre') o.nombre = a[++i] || uso();
    else if (a[i] === '--revisar') o.revisar = true;
    else if (a[i].startsWith('--')) uso();
    else o.pos.push(a[i]);
  }
  if (o.pos.length < 1 || (!o.revisar && o.pos.length < 2)) uso();
  [o.dir, o.url] = o.pos;
  if (o.url) o.url = o.url.replace(/\/+$/, '');
  if (o.url && !/^https?:\/\//.test(o.url)) uso();
  // La contraseña viaja en el inicio de sesión: por http solo dentro de la red de casa.
  if (o.url && o.url.startsWith('http://')) {
    const h = new URL(o.url).hostname;
    if (!/^(localhost|127\.|10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.|\[?::1\]?$|[^.]+$|.+\.local$)/.test(h)) console.error(`Aviso: ${o.url} va sin cifrar (http) y no parece de tu red: tu contraseña viajaría a la vista. Usa https://.`);
  }
  return o;
}

function leerMensajes(dir) {
  const f = path.join(dir, 'mensajes.jsonl');
  const lineas = fs.readFileSync(f, 'utf8').split('\n');
  const v = [];
  let malas = 0;
  for (const l of lineas) {
    if (!l.trim()) continue;
    try {
      const m = JSON.parse(l);
      if (typeof m.ts !== 'number' || typeof m.de !== 'string') { malas++; continue; }
      v.push(m);
    } catch { malas++; }
  }
  return { mensajes: v, malas };
}

// Sin terminal (entrada redirigida) se lee línea a línea con un solo lector, para no perder líneas.
let lector = null;
const cola = [];
const esperando = [];
function siguienteLinea() {
  if (!lector) {
    lector = readline.createInterface({ input: process.stdin, terminal: false });
    lector.on('line', (l) => (esperando.length ? esperando.shift()(l) : cola.push(l)));
    lector.on('close', () => { while (esperando.length) esperando.shift()(null); });
  }
  if (cola.length) return Promise.resolve(cola.shift());
  return new Promise((r) => esperando.push(r));
}

function preguntar(texto, oculto = false) {
  return new Promise((resolve, reject) => {
    if (!process.stdin.isTTY) {
      process.stderr.write(texto + (oculto ? '\n' : ''));
      siguienteLinea().then((l) => (l === null ? reject(new Error('Faltan datos en la entrada')) : resolve(l)));
      return;
    }
    if (!oculto) {
      const rl = readline.createInterface({ input: process.stdin, output: process.stderr });
      rl.question(texto, (r) => { rl.close(); resolve(r); });
      return;
    }
    process.stderr.write(texto);
    const ent = process.stdin;
    ent.setRawMode(true);
    ent.resume();
    ent.setEncoding('utf8');
    let r = '';
    const alLeer = (c) => {
      for (const ch of c) {
        if (ch === '\r' || ch === '\n' || ch === '\u0004') {
          ent.setRawMode(false); ent.pause(); ent.removeListener('data', alLeer);
          process.stderr.write('\n');
          resolve(r);
          return;
        }
        if (ch === '\u0003') { process.stderr.write('\n'); process.exit(130); }
        if (ch === '\u007f' || ch === '\b') r = r.slice(0, -1);
        else r += ch;
      }
    };
    ent.on('data', alLeer);
  });
}

async function api(o, metodo, ruta, cuerpo, tipo = 'application/json') {
  const h = { cookie: o.cookie || '' };
  if (cuerpo !== undefined) h['content-type'] = tipo;
  const r = await fetch(o.url + ruta, { method: metodo, headers: h, body: tipo === 'application/json' && cuerpo !== undefined && typeof cuerpo !== 'string' ? JSON.stringify(cuerpo) : cuerpo });
  const texto = await r.text();
  let d = {};
  try { d = texto ? JSON.parse(texto) : {}; } catch { d = { error: texto.slice(0, 200) }; }
  return { estado: r.status, d, r };
}

async function entrar(o) {
  const usuario = (await preguntar('Usuario de Crewdeck: ')).trim();
  const contrasena = await preguntar('Contraseña: ', true);
  let totp;
  for (let intento = 0; intento < 3; intento++) {
    const { estado, d, r } = await api(o, 'POST', '/api/sesion', { usuario, contrasena, totp });
    if (estado === 200) {
      const c = (r.headers.get('set-cookie') || '').split(';')[0];
      if (!c) throw new Error('Crewdeck no devolvió la sesión');
      o.cookie = c;
      return;
    }
    if (d.falta_totp) {
      if (totp) console.error(d.error);
      totp = (await preguntar('Código de verificación: ')).trim();
      continue;
    }
    throw new Error(d.error || `No se pudo iniciar sesión (${estado})`);
  }
  throw new Error('Demasiados códigos fallidos');
}

async function main() {
  const o = leerArgs();
  const { mensajes, malas } = leerMensajes(o.dir);
  const porCanal = {};
  const archivos = new Map();
  for (const m of mensajes) {
    const c = m.canal || 'sala';
    porCanal[c] = (porCanal[c] || 0) + 1;
    for (const a of m.archivos || []) if (a && idValido(a.id)) archivos.set(a.id, a);
  }
  const faltan = [...archivos.keys()].filter((id) => !fs.existsSync(path.join(o.dir, 'archivos', id)));
  console.log(`Mensajes: ${mensajes.length}${malas ? ` (${malas} líneas no válidas, se omiten)` : ''}`);
  for (const [c, n] of Object.entries(porCanal)) console.log(`  · ${c === 'sala' ? o.nombre : `${o.nombre} · ${CANALES[c] || c}`}: ${n}`);
  console.log(`Adjuntos: ${archivos.size}${faltan.length ? ` (${faltan.length} no están en archivos/)` : ''}`);
  if (o.revisar) return;

  const cuerpo = JSON.stringify({ nombre: o.nombre, canales: CANALES, mensajes });
  if (cuerpo.length > MAX_ENVIO) throw new Error('Demasiados mensajes para un solo envío (más de 95 MB)');
  await entrar(o);
  try {
    const { estado, d } = await api(o, 'POST', '/api/salas/importar', cuerpo, 'application/json');
    if (estado !== 200) throw new Error(d.error || `La importación falló (${estado})`);
    console.log(`Importados ${d.mensajes} mensajes en ${d.salas.length} sala(s).`);
    let subidos = 0;
    const fallidos = [];
    for (const id of d.adjuntos_pendientes || []) {
      if (!idValido(id)) { fallidos.push(`${String(id).slice(0, 80)} (nombre no válido)`); continue; }
      const f = path.join(o.dir, 'archivos', id);
      if (!fs.existsSync(f)) { fallidos.push(`${id} (no está en archivos/)`); continue; }
      const r = await api(o, 'PUT', `/api/adjuntos/${encodeURIComponent(id)}`, fs.readFileSync(f), 'application/octet-stream');
      if (r.estado === 200) subidos++;
      else fallidos.push(`${id} (${r.d.error || r.estado})`);
      process.stderr.write(`\rAdjuntos subidos: ${subidos}/${d.adjuntos_pendientes.length}`);
    }
    if ((d.adjuntos_pendientes || []).length) process.stderr.write('\n');
    if (fallidos.length) console.log(`No se pudieron subir ${fallidos.length} adjuntos:\n  ${fallidos.join('\n  ')}`);
    console.log('Listo.');
  } finally {
    await api(o, 'DELETE', '/api/sesion').catch(() => {});
    if (lector) lector.close();
  }
}

main().catch((e) => { console.error(`Error: ${e.message}`); process.exit(1); });
