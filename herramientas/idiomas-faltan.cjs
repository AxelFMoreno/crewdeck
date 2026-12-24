// Junta los textos que la web mostraría sin traducir, corriendo las pruebas de pantalla tal cual (en español).
// Se carga antes de una prueba de jsdom; abre cada ventana con ?faltan=<idioma>, y al salir añade lo que juntó al
// archivo FALTAN_SALIDA (una frase por línea, en JSON).
//   FALTAN_SALIDA=/tmp/faltan.txt FALTAN_IDIOMA=en NODE_PATH=~/pruebas-dom/node_modules \
//     node -r ./herramientas/idiomas-faltan.cjs pruebas/prueba-web-dom.cjs
// Luego: node herramientas/idiomas.mjs --faltan /tmp/faltan.txt  (quita lo que ya está y agrupa lo que falta).
'use strict';
const Module = require('module');
const fs = require('fs');
const idioma = process.env.FALTAN_IDIOMA || 'en';
const salida = process.env.FALTAN_SALIDA;
const todos = new Set();
const original = Module._load;
Module._load = function (pedido, ...resto) {
  const m = original.call(this, pedido, ...resto);
  if (pedido !== 'jsdom' || m.__faltan) return m;
  class JSDOM extends m.JSDOM {
    constructor(html, op = {}) {
      if (op.url) {
        const u = new URL(op.url);
        u.searchParams.set('faltan', idioma);
        op = { ...op, url: u.toString() };
      }
      super(html, op);
      const w = this.window;
      let s = null;
      Object.defineProperty(w, '__crewdeckFaltan', { configurable: true, get: () => s, set: (v) => { s = v; const add = v.add.bind(v); v.add = (x) => (todos.add(x), add(x)); } });
    }
  }
  const nuevo = { ...m, JSDOM, __faltan: true };
  return nuevo;
};
process.on('exit', () => {
  if (salida && todos.size) fs.appendFileSync(salida, [...todos].map((x) => JSON.stringify(x)).join('\n') + '\n');
});
