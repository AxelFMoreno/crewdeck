// Textos visibles de Crewdeck para los diccionarios (decisión del proyecto, 2026-12-22: todo en español y en inglés).
// La clave es el texto en español tal como queda en pantalla (espacios juntados), y los datos van como {1}, {2}…
//   - web/app.js: cadenas '…'/"…" y plantillas `…` (texto entre etiquetas y atributos visibles: placeholder,
//     title, aria-label, alt). Un ${…} que da HTML (iconos, listas) corta el texto; uno que da un dato es {n}.
//   - nucleo/src/*.rs: cadenas que la gente ve (errores de la API, bitácora, avisos, Telegram); fuera las pruebas,
//     los registros del servidor (eprintln!), SQL y órdenes. Los {x} de format! pasan a {1}, {2}…
//   - android/…/*.java: cadenas y concatenaciones que van a la pantalla (Idioma.java las traduce al mostrarlas).
// Uso desde idiomas.mjs; también suelto: node herramientas/idiomas-extraer.mjs [web|nucleo|android] (lista las claves).
import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const raiz = join(dirname(fileURLToPath(import.meta.url)), '..');
const MARCA = '\u0001';

// ¿Parece un texto para personas (y no código, un selector, una ruta o un nombre interno)?
export function esTexto(s) {
  const t = s.replace(new RegExp(MARCA + '\\d*', 'g'), '').replace(/\{\d+\}/g, '').trim();
  if (t.length < 2 || !/[A-Za-zÁÉÍÓÚáéíóúñÑ]{2,}/.test(t) || !/[a-záéíóúñ]/.test(t)) return false;
  if (/^[a-z][A-Za-z0-9]*$/.test(t) || /^[a-z0-9_-]+$/.test(t)) return false; // identificadores
  if (/^(i-|#|\.|\[|\/|--|data-|aria-|https?:|mailto:|\(prefers|[a-z-]+:[^ ]|[a-z]+\[)/.test(t)) return false;
  if (/=>|[;{}]|\$\(|\bfunction\b|\bconst\b|\breturn\b|===|!==|&&|\|\|/.test(t)) return false;
  if (/^[a-z.#[\]=*~^$|"' >+:()_-]+$/i.test(t) && !/ [a-záéíóúñ]+ /.test(' ' + t + ' ')) return /[áéíóúñ¿¡]/.test(t) || /^[A-ZÁÉÍÓÚ][a-záéíóúñ]+( [a-záéíóúñ]+)*$/.test(t);
  if (/^(SELECT|INSERT|UPDATE|DELETE|CREATE|PRAGMA|ALTER|DROP)\b/.test(t)) return false;
  return true;
}
// Junta espacios y numera los datos: «Hola \u0001 tienes \u0001» → «Hola {1} tienes {2}».
function normal(s) {
  let k = 0;
  s = s.replace(/\s+/g, ' ').trim();
  // Un dato solo al borde, pegado a puntuación, se queda; pero los que quedan solos no son texto.
  return s.replace(new RegExp(MARCA, 'g'), () => `{${++k}}`);
}

// ---------- web/app.js ----------
export function extraerWeb(app) {
  const claves = new Set();
  const poner = (s) => { const n = normal(s); if (esTexto(n)) claves.add(n); };
  const deHtml = (s) => {
    for (const parte of s.split(/<[^>]*>/)) poner(parte.replace(/&nbsp;/g, ' ').replace(/&amp;/g, '&').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&#39;/g, "'"));
    for (const m of s.matchAll(/\b(?:placeholder|title|aria-label|alt)="([^"]*)"/g)) poner(m[1]);
  };
  let i = 0;
  const cadenas = [];
  // Una expresión ${…} que da un dato (texto) y no HTML.
  const esDato = (e) => {
    e = e.trim();
    if (/\bic\(|<|\.map\(|\.join\(|Html\b|html\b|^(boton|icono|chip|fila|lista|tarjeta)\w*\(/.test(e)) return false;
    return true;
  };
  function cadena(q) {
    i++;
    let out = '';
    while (i < app.length && app[i] !== q) {
      if (app[i] === '\\') { const c = app[i + 1]; out += c === 'n' ? '\n' : c; i += 2; continue; }
      if (app[i] === '\n') break;
      out += app[i]; i++;
    }
    i++;
    return out;
  }
  function plantilla() { // devuelve el texto con MARCA en los datos y <x> en lo que da HTML
    let out = '';
    while (i < app.length) {
      const c = app[i];
      if (c === '\\') { const d = app[i + 1]; out += d === 'n' ? '\n' : d; i += 2; continue; }
      if (c === '`') { i++; return out; }
      if (c === '$' && app[i + 1] === '{') {
        i += 2;
        let p = 1;
        const ini = i;
        while (i < app.length && p) {
          const d = app[i];
          if (d === '`') { i++; deHtml(plantilla()); continue; }
          if (d === "'" || d === '"') { cadenas.push(cadena(d)); continue; }
          if (d === '/' && app[i + 1] === '/') { while (i < app.length && app[i] !== '\n') i++; continue; }
          if (d === '{') p++;
          else if (d === '}') p--;
          i++;
        }
        out += esDato(app.slice(ini, i - 1)) ? MARCA : '<x>';
        continue;
      }
      out += c; i++;
    }
    return out;
  }
  // ¿Una / aquí empieza una expresión regular? (después de ( , = : [ ! & | ? { } ; o al empezar una línea)
  const antesRegex = (j) => { let k = j - 1; while (k >= 0 && /[ \t]/.test(app[k])) k--; return k < 0 || /[(,=:[!&|?{};\n]/.test(app[k]) || /\breturn$/.test(app.slice(Math.max(0, k - 6), k + 1)); };
  while (i < app.length) {
    const c = app[i];
    if (c === '/' && app[i + 1] === '/') { while (i < app.length && app[i] !== '\n') i++; continue; }
    if (c === '/' && app[i + 1] === '*') { i = app.indexOf('*/', i + 2) + 2; continue; }
    if (c === '/' && antesRegex(i)) { // salta la expresión regular
      i++;
      let clase = false;
      while (i < app.length && app[i] !== '\n') {
        if (app[i] === '\\') { i += 2; continue; }
        if (app[i] === '[') clase = true;
        else if (app[i] === ']') clase = false;
        else if (app[i] === '/' && !clase) { i++; break; }
        i++;
      }
      continue;
    }
    if (c === '`') { i++; deHtml(plantilla()); continue; }
    if (c === "'" || c === '"') { cadenas.push(cadena(c)); continue; }
    i++;
  }
  for (const s of cadenas) (/[<>]/.test(s) ? deHtml(s) : s.split(/\n+/).forEach(poner));
  return claves;
}

// ---------- nucleo/src/*.rs ----------
export function extraerRust(src) {
  const claves = new Set();
  // Fuera el módulo de pruebas (todo lo que sigue a #[cfg(test)] al nivel del archivo).
  const p = src.search(/^#\[cfg\(test\)\]/m);
  if (p >= 0) src = src.slice(0, p);
  for (const linea of src.split('\n')) {
    const t = linea.trim();
    if (/^(\/\/|\/\*|\*)/.test(t) || /\b(eprintln!|println!|eprint!|print!|debug!|trace!|log::|#\[)/.test(t)) continue;
    for (const m of t.matchAll(/(?<![A-Za-z0-9_])"((?:[^"\\]|\\.)*)"/g)) {
      let s = m[1].replace(/\\n/g, '\n').replace(/\\"/g, '"').replace(/\\\\/g, '\\');
      if (/^(SELECT|INSERT|UPDATE|DELETE|CREATE|PRAGMA|ALTER|DROP|BEGIN|COMMIT)\b/i.test(s.trim())) continue;
      if (/^[-\/]|^\w+=|\{\{|^[a-z0-9_.:\/-]+$|\.(sh|rs|json|conf|service|toml|yml)\b/.test(s.trim())) continue;
      // Los datos de format! ({x}, {}, {:?}, {x:.1}) pasan a la marca.
      s = s.replace(/\{[A-Za-z0-9_.]*(?::[^}]*)?\}/g, MARCA);
      for (const parte of s.split(/\n+/)) {
        const n = normal(parte);
        if (esTexto(n) && / /.test(n) && /^[¿¡«"(A-ZÁÉÍÓÚ0-9{]/.test(n)) claves.add(n);
      }
    }
  }
  return claves;
}

// ---------- android/app/src/main/java/app/crewdeck/*.java ----------
// Cadenas y concatenaciones («Hay " + n + " fotos» → «Hay {1} fotos»); fuera los registros (Log.*) y lo que no es texto.
export function extraerJava(src) {
  const T = [];
  for (let i = 0; i < src.length;) {
    const c = src[i];
    if (src.startsWith('//', i)) { i = src.indexOf('\n', i); if (i < 0) break; continue; }
    if (src.startsWith('/*', i)) { i = src.indexOf('*/', i) + 2; continue; }
    if (c === '"' || c === "'") {
      let j = i + 1, v = '';
      while (src[j] !== c) { if (src[j] === '\\') { v += src[j + 1] === 'n' ? '\n' : src[j + 1]; j += 2; } else v += src[j++]; }
      T.push({ t: c === '"' ? 's' : 'c', v }); i = j + 1; continue;
    }
    if (/\s/.test(c)) { i++; continue; }
    const m = /^[A-Za-z0-9_$]+/.exec(src.slice(i, i + 80));
    if (m) { T.push({ t: 'w', v: m[0] }); i += m[0].length; continue; }
    T.push({ t: 'p', v: c }); i++;
  }
  const par = (j, dir) => { // índice del paréntesis que cierra/abre el de j
    const a = dir > 0 ? '([' : ')]', b = dir > 0 ? ')]' : '([';
    for (let p = 0; ; j += dir) { if (a.includes(T[j].v) && T[j].t === 'p') p++; else if (b.includes(T[j].v) && T[j].t === 'p' && --p === 0) return j; }
  };
  const izq = (i) => { // primer token del operando que termina en i
    let j = i;
    for (;;) {
      if (T[j].t === 'p' && (T[j].v === ')' || T[j].v === ']')) { j = par(j, -1); if (j > 0 && T[j - 1].t === 'w') j--; }
      else if (T[j].t === 'p') return j + 1;
      if (j > 1 && T[j - 1].v === '.') { j -= 2; continue; }
      return j;
    }
  };
  const der = (i) => { // último token del operando que empieza en i
    let j = i;
    if (T[j].t === 'p' && T[j].v === '(') j = par(j, 1);
    for (;;) {
      if (T[j + 1] && T[j + 1].t === 'p' && (T[j + 1].v === '(' || T[j + 1].v === '[')) { j = par(j + 1, 1); continue; }
      if (T[j + 1] && T[j + 1].v === '.' && T[j + 2] && T[j + 2].t === 'w') { j += 2; continue; }
      return j;
    }
  };
  const claves = new Set();
  const hecho = new Set();
  for (let i = 0; i < T.length; i++) {
    if (T[i].t !== 's' || hecho.has(i)) continue;
    // La cadena entera: hacia atrás y hacia delante mientras haya « + ».
    let ini = i, fin = i;
    while (ini > 1 && T[ini - 1].v === '+' && T[ini - 2].t !== 'p' || ini > 1 && T[ini - 1].v === '+' && /[)\]]/.test(T[ini - 2].v)) ini = izq(ini - 2);
    while (T[fin + 1] && T[fin + 1].v === '+' && T[fin + 2] && T[fin + 2].v !== '+') fin = der(fin + 2);
    // ¿Es un registro? Log.x( … justo antes.
    const antes = T.slice(Math.max(0, ini - 4), ini).map((x) => x.v).join('');
    if (/Log\.[a-z]+\($|\.(put|optString|optInt|optBoolean|optJSONObject|optJSONArray|getString|has|equals|startsWith|endsWith|contains|exec|split|replace|matches|setAction|getSystemService|header|setRequestProperty|getHeaderField)\($/.test(antes)) { for (let k = ini; k <= fin; k++) hecho.add(k); continue; }
    let s = '';
    for (let k = ini; k <= fin; k++) {
      if (T[k].t === 's') { s += T[k].v; hecho.add(k); }
      else if (T[k].v === '+' && (T[k - 1]?.t === 's' || /[)\]\w]/.test(T[k - 1]?.v || '')) && k > ini && k < fin) continue;
      else { const e = der(k); s += MARCA; k = e; }
    }
    for (const parte of s.split(/\n+/)) {
      const n = normal(parte);
      if (esTexto(n) && /^[¿¡«"(A-ZÁÉÍÓÚ0-9{]/.test(n) && !/^[A-Z][A-Za-z]+$/.test(n) || esTexto(n) && / /.test(n) && /^[¿¡«"(A-ZÁÉÍÓÚ0-9{]/.test(n)) claves.add(n);
    }
  }
  return claves;
}

export function todas() {
  const web = extraerWeb(readFileSync(join(raiz, 'web', 'app.js'), 'utf8'));
  const nucleo = new Set();
  for (const f of readdirSync(join(raiz, 'nucleo', 'src')).filter((x) => x.endsWith('.rs')).sort()) {
    for (const k of extraerRust(readFileSync(join(raiz, 'nucleo', 'src', f), 'utf8'))) nucleo.add(k);
  }
  const android = new Set();
  const dj = join(raiz, 'android', 'app', 'src', 'main', 'java', 'app', 'crewdeck');
  for (const f of readdirSync(dj).filter((x) => x.endsWith('.java') && x !== 'Idioma.java').sort()) {
    for (const k of extraerJava(readFileSync(join(dj, f), 'utf8'))) android.add(k);
  }
  return { web, nucleo, android };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const { web, nucleo, android } = todas();
  const que = process.argv[2];
  const l = que === 'web' ? web : que === 'nucleo' ? nucleo : que === 'android' ? android : new Set([...web, ...nucleo, ...android]);
  console.log([...l].sort().join('\n'));
  console.error(`web ${web.size} · núcleo ${nucleo.size} · android ${android.size} · juntas ${new Set([...web, ...nucleo, ...android]).size}`);
}
