#!/usr/bin/env node
// Traducciones de la web (encargo 55a). La clave es el texto en español; cada idioma tiene web/idiomas/<código>.json.
// Busca en web/app.js los textos que ya pasan por la traducción y dice qué falta y qué sobra en cada diccionario:
//   - las llamadas tr('…') (y las ramas de tr(cond ? '…' : '…')) y las claves marcadas con trK('…');
//   - los títulos de página: ponerTitulo('…', '…');
//   - el menú: grupos y entradas de NAV (nombre y descripción) y los nombres de rol.
// Esas son obligatorias: si falta una, sale con código 1. Además cuenta los textos que saca
// herramientas/idiomas-extraer.mjs (lo que traduce la capa de la web, los avisos del núcleo y la app de Android, 2026-12-22): esos se
// informan pero no hacen fallar, porque el extractor también recoge algún texto que no se ve.
// Uso: node herramientas/idiomas.mjs [--json] [--pendientes] [--sobran]
import { readFileSync, readdirSync } from 'node:fs';
import { todas } from './idiomas-extraer.mjs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const raiz = join(dirname(fileURLToPath(import.meta.url)), '..');
const app = readFileSync(join(raiz, 'web', 'app.js'), 'utf8');
const claves = new Set();
const cadena = String.raw`'((?:[^'\\]|\\.)*)'`;
const limpiar = (s) => s.replace(/\\'/g, "'").replace(/\\\\/g, '\\');
const poner = (s) => { if (s && !s.includes('${')) claves.add(limpiar(s)); };

for (const m of app.matchAll(new RegExp(String.raw`\btr\(\s*` + cadena, 'g'))) poner(m[1]);
// tr(cond ? 'a' : 'b'), también encadenados: todas las cadenas dentro de los paréntesis (sin paréntesis anidados).
for (const m of app.matchAll(/\btr\(([^()]*\?[^()]*)\)/g)) for (const x of m[1].slice(m[1].indexOf('?')).matchAll(new RegExp(cadena, 'g'))) poner(x[1]);
// trK('…') marca una clave que se traduce después con tr(variable) (p. ej. los nombres de una lista).
for (const m of app.matchAll(new RegExp(String.raw`\btrK\(\s*` + cadena, 'g'))) poner(m[1]);
for (const m of app.matchAll(new RegExp(String.raw`ponerTitulo\(\s*` + cadena + String.raw`(?:\s*,\s*` + cadena + ')?', 'g'))) { poner(m[1]); poner(m[2]); }

// NAV: const NAV = [ ['Grupo', [ ['k', 'i-x', 'Nombre', 'Descripción'], … ]], … ];
const i = app.indexOf('const NAV = [');
const nav = app.slice(i, app.indexOf('\n  ];', i));
for (const m of nav.matchAll(new RegExp(String.raw`\[\s*` + cadena + String.raw`\s*,\s*\[`, 'g'))) poner(m[1]);
for (const m of nav.matchAll(new RegExp(String.raw`\[\s*` + cadena + String.raw`\s*,\s*'i-[a-z-]+'\s*,\s*` + cadena + String.raw`\s*,\s*` + cadena, 'g'))) { poner(m[2]); poner(m[3]); }
const cg = app.match(/const CON_PC = '([^']+)'/);
if (cg) poner(cg[1]);
const rol = app.match(/const nombreRol = [^\n]*/);
if (rol) for (const m of rol[0].matchAll(new RegExp(cadena, 'g'))) if (/^[A-ZÁÉÍÓÚ]/.test(m[1])) poner(m[1]);

const extra = todas();
const capa = new Set([...extra.web, ...extra.nucleo, ...extra.android]);
const dir = join(raiz, 'web', 'idiomas');
let falta = false;
const informe = {};
for (const f of readdirSync(dir).filter((x) => x.endsWith('.json')).sort()) {
  const dic = JSON.parse(readFileSync(join(dir, f), 'utf8'));
  const faltan = [...claves].filter((k) => !(k in dic)).sort();
  const pendientes = [...capa].filter((k) => !claves.has(k) && !(k in dic)).sort();
  // «Sobran»: ni las pide el código ni las saca el extractor (pueden ser textos que solo se ven armados en pantalla).
  const sobran = Object.keys(dic).filter((k) => !claves.has(k) && !capa.has(k)).sort();
  informe[f] = { claves: claves.size, faltan, extraidas: capa.size, pendientes, sobran };
  if (faltan.length) falta = true;
}
if (process.argv.includes('--json')) console.log(JSON.stringify(informe, null, 2));
else for (const [f, x] of Object.entries(informe)) {
  console.log(`${f}: ${x.claves - x.faltan.length}/${x.claves} obligatorias · ${x.extraidas - x.pendientes.length}/${x.extraidas} extraídas · ${x.sobran.length} solo del diccionario`);
  for (const k of x.faltan) console.log(`  falta: ${k}`);
  if (process.argv.includes('--pendientes')) for (const k of x.pendientes) console.log(`  pendiente: ${k}`);
  if (process.argv.includes('--sobran')) for (const k of x.sobran) console.log(`  sobra: ${k}`);
}
process.exit(falta ? 1 : 0);
