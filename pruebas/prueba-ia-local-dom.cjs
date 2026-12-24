/* Prueba con jsdom del encargo 64: IA local. La tarjeta de la tienda, el complemento que lleva a la sección,
   Ajustes → IA local (encontrado en este servidor, instalar con la GPU detectada y Open WebUI, bajar un modelo con su
   avance, «Usar como agente» en una sala, borrar y quitar), la tarjeta del agente local, su ficha (Modelo) y su icono
   en la sala, y un Ollama caído. Con las respuestas de Lucas (2026-12-21): al instalar en otro equipo se elige
   «Abierto en la red de casa» o «Solo a través de Crewdeck», y la tarjeta enciende (MAC, Wake-on-LAN) y apaga su equipo.
   NODE_PATH=~/pruebas-dom/node_modules node pruebas/prueba-ia-local-dom.cjs */
'use strict';
const { spawn } = require('child_process');
const path = require('path');
const fs = require('fs');
const { TextDecoder } = require('util');
const { JSDOM } = require('jsdom');

const RAIZ = path.resolve(__dirname, '..');
let fallos = 0, pasos = 0;
const ok = (cond, txt) => { pasos++; if (cond) console.log('  bien ·', txt); else { fallos++; console.log('  MAL  ·', txt); } };
const espera = (ms) => new Promise((r) => setTimeout(r, ms));
async function hasta(fn, txt, ms = 5000) {
  const fin = Date.now() + ms;
  while (Date.now() < fin) { try { if (fn()) return ok(true, txt); } catch (e) { /* aún no */ } await espera(40); }
  ok(false, txt + ' (tiempo agotado)');
}
// Antes de arrancar la API falsa, espera a que el puerto quede libre: la de la prueba anterior puede seguir cerrándose.
function puertoLibre(puerto) {
  return new Promise((ok, mal) => {
    let n = 0;
    const probar = () => {
      const s = require('net').createServer();
      s.once('error', () => { if (++n > 100) mal(new Error(`el puerto ${puerto} sigue ocupado`)); else setTimeout(probar, 100); });
      s.listen(puerto, () => s.close(() => ok()));
    };
    probar();
  });
}
async function arrancarFalsa(puerto, ...resto) {
  await puertoLibre(puerto);
  return arrancarFalsaYa(puerto, ...resto);
}
function arrancarFalsaYa(puerto, extra) {
  return new Promise((res, rej) => {
    const p = spawn(process.execPath, [path.join(RAIZ, 'pruebas/api-falsa.js'), '--puerto', String(puerto), ...extra], { env: { ...process.env, CODIGO: 'ABC123' } });
    p.stdout.on('data', (d) => { if (String(d).includes('http://localhost')) res(p); });
    p.on('error', rej);
    setTimeout(() => rej(new Error('la API falsa no arrancó')), 5000);
  });
}
// EventSource mínimo sobre fetch (jsdom no lo trae): basta para los eventos de la sala. w.__sinSSE = true los descarta.
function ponerSSE(w) {
  class ES {
    constructor(url) { this.url = url; this.readyState = 0; this.ls = {}; this.ctl = new AbortController(); this.ir(); }
    addEventListener(t, f) { (this.ls[t] = this.ls[t] || []).push(f); }
    close() { this.readyState = 2; this.ctl.abort(); }
    disparar(t, data) { if (w.__sinSSE) return; const ev = { type: t, data }; (this.ls[t] || []).forEach((f) => f(ev)); }
    async ir() {
      try {
        const r = await w.fetch(this.url, { signal: this.ctl.signal });
        this.readyState = 1;
        if (this.onopen) this.onopen({});
        const dec = new TextDecoder();
        let buf = '';
        for await (const trozo of r.body) {
          buf += dec.decode(trozo, { stream: true });
          let i;
          while ((i = buf.indexOf('\n\n')) >= 0) {
            const bloque = buf.slice(0, i); buf = buf.slice(i + 2);
            let ev = 'message'; const datos = [];
            for (const l of bloque.split('\n')) { if (l.startsWith('event:')) ev = l.slice(6).trim(); else if (l.startsWith('data:')) datos.push(l.slice(5).replace(/^ /, '')); }
            if (datos.length) this.disparar(ev, datos.join('\n'));
          }
        }
      } catch (e) { /* cerrado */ }
      if (this.readyState !== 2) { this.readyState = 2; if (this.onerror) this.onerror({}); }
    }
  }
  ES.CLOSED = 2;
  w.EventSource = ES;
}
const ventanas = [];
async function abrir(base, hash = '', fija = '') {
  const html = fs.readFileSync(path.join(RAIZ, 'web/index.html'), 'utf8').replace(/<script src="app\.js[^"]*"><\/script>/, '');
  const dom = new JSDOM(html, { url: base + '/' + hash, runScripts: 'outside-only', pretendToBeVisual: true });
  const w = dom.window;
  let galleta = '';
  w.fetch = async (url, op = {}) => {
    const h = { ...(op.headers || {}) };
    if (galleta || fija) h.Cookie = [galleta, fija].filter(Boolean).join('; ');
    const r = await fetch(new URL(url, base), { ...op, headers: h });
    const sc = r.headers.get('set-cookie');
    if (sc) { const m = /crewdeck_sesion=([^;]*)/.exec(sc); galleta = m && m[1] ? 'crewdeck_sesion=' + m[1] : ''; }
    return r;
  };
  w.Element.prototype.scrollIntoView = function () {};
  w.confirm = () => (w.__confirmar === undefined ? true : w.__confirmar);
  w.HTMLFormElement.prototype.requestSubmit = w.HTMLFormElement.prototype.requestSubmit || function () { this.dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true })); };
  ponerSSE(w);
  w.eval(fs.readFileSync(path.join(RAIZ, 'web/app.js'), 'utf8'));
  ventanas.push(w);
  return w;
}
const escribir = (w, sel, v) => { const e = w.document.querySelector(sel); e.value = v; e.dispatchEvent(new w.Event('input', { bubbles: true })); };
const clic = (w, sel) => w.document.querySelector(sel).click();
const texto = (w, sel) => (w.document.querySelector(sel) || {}).textContent || '';
async function entrar(w, usuario, clave = 'prueba1234') {
  await hasta(() => w.document.querySelector('#l-usuario'), `${usuario}: inicio de sesión`);
  escribir(w, '#l-usuario', usuario); escribir(w, '#l-contrasena', clave); clic(w, '#login button[type=submit]');
  await hasta(() => w.document.querySelector('#titulo'), `${usuario}: dentro`, 6000);
}
const ir = async (w, k) => { w.location.hash = '#/' + k; await espera(150); };
const enviar = (w, f) => f.dispatchEvent(new w.Event('submit', { bubbles: true, cancelable: true }));
async function apiComo(base, usuario) {
  const r = await fetch(base + '/api/sesion', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ usuario, contrasena: 'prueba1234' }) });
  const g = /crewdeck_sesion=([^;]*)/.exec(r.headers.get('set-cookie') || '');
  const cookie = 'crewdeck_sesion=' + (g ? g[1] : '');
  return async (metodo, url, cuerpo) => {
    const x = await fetch(base + url, { method: metodo, headers: { Cookie: cookie, 'Content-Type': 'application/json' }, body: cuerpo ? JSON.stringify(cuerpo) : undefined });
    return { estado: x.status, datos: await x.json().catch(() => null) };
  };
}

const $ = (w, s) => w.document.querySelector(s);
const $$ = (w, s) => [...w.document.querySelectorAll(s)];
const hay = (w, s) => !!$(w, s);
const aviso = (w) => texto(w, '#aviso');
const IA = '#aj-ia-c';
const servidor = (w, i) => $$(w, `${IA} .ia-s`)[i];

async function principal() {
  const B = 'http://localhost:9051', p = await arrancarFalsa(9051, ['--listo', '--usuarios', '--monitoreo', '--ia-detectado']);
  try {
    const apiL = await apiComo(B, 'lucia'), apiA = await apiComo(B, 'admin');
    ok((await apiL('GET', '/api/ia-local')).estado === 403, 'un miembro no ve la IA local (403)');
    const sala = (await apiA('POST', '/api/salas', { nombre: 'Taller' })).datos;

    console.log('Tienda y complementos');
    const w = await abrir(B, '#/tienda');
    await entrar(w, 'admin');
    await hasta(() => hay(w, 'a.td-ia'), 'la tienda tiene la tarjeta de la IA local');
    ok($(w, 'a.td-ia').getAttribute('href') === '#/ajustes/ia-local' && /Ollama y Open WebUI/.test(texto(w, 'a.td-ia')) && hay(w, 'a.td-ia use[href="#a-ia"]'), 'con su icono, y lleva a Ajustes → IA local');
    await ir(w, 'ajustes/complementos');
    await hasta(() => hay(w, '[data-co=ia-local] a.boton'), 'el complemento IA local tiene «Abrir IA local»');
    ok(!/Aún no se puede instalar/.test(texto(w, '[data-co=ia-local]')), 'y ya no dice «Aún no se puede instalar»');
    clic(w, 'a.td-ia, [data-co=ia-local] a.boton');
    await ir(w, 'ajustes/ia-local');

    console.log('Encontrado en este servidor');
    await hasta(() => hay(w, `${IA} .ia-det`), 'Ajustes → IA local: «Encontré Ollama en este servidor»');
    ok(/0\.12\.6/.test(texto(w, `${IA} .ia-det`)) && /127\.0\.0\.1:11434/.test(texto(w, `${IA} .ia-det`)), 'con su versión y su dirección');
    ok(/IA local/.test(texto(w, '#aj-ia')) && $(w, '#aj-ia').closest('section').querySelector('use[href="#a-ia"]'), 'la sección tiene su título y su icono');
    clic(w, '[data-ia-acc=anadir-detectado]');
    await hasta(() => servidor(w, 0) && !hay(w, `${IA} .ia-det`), 'añadirlo: sale en la lista');
    ok(/Funcionando/.test(texto(w, `${IA} .ia-s .chip`)) && /Añadido/.test(texto(w, `${IA} .ia-s`)) && /gemma3:4b/.test(texto(w, `${IA} .ia-modelos`)), 'funcionando, añadido y con sus modelos');
    ok(/Ollama añadido/.test(aviso(w)), 'lo avisa');

    console.log('Instalar');
    clic(w, '[data-ia-acc=abrir]');
    await hasta(() => hay(w, '[data-ia-instalar] select'), 'elegir equipo');
    const opciones = $$(w, '[data-ia-instalar] select option').map((x) => x.textContent);
    ok(/este servidor/.test(opciones[0]) && opciones.includes('nas-casa') && !opciones.includes('i5-apps'), `este servidor y los de SSH, no los del agente de equipo (${opciones.join(', ')})`);
    await hasta(() => /Sin GPU/.test(texto(w, '[data-ia-gpu]')) && /procesador/.test(texto(w, '[data-ia-gpu]')), 'dice la GPU de este servidor (sin GPU: con el procesador)');
    ok(!hay(w, '[data-ia-instalar] [name=exposicion]'), 'en este servidor no pregunta cómo se llega (siempre 127.0.0.1)');
    ok(/Mis apps/.test(texto(w, '[data-ia-webui-caja]')), 'Open WebUI en este servidor: se abre desde Mis apps');
    $(w, '[data-ia-instalar] [name=mi_contrasena]').value = 'prueba1234';
    enviar(w, $(w, '[data-ia-instalar]'));
    await hasta(() => /Ya hay un Ollama en ese equipo/.test(texto(w, '[data-ia-instalar] .error')), 'en este servidor ya hay uno añadido: lo explica');
    const sel = $(w, '[data-ia-instalar] select');
    sel.value = [...sel.options].find((o) => o.textContent === 'nas-casa').value;
    sel.dispatchEvent(new w.Event('change', { bubbles: true }));
    await hasta(() => /NVIDIA Container Toolkit/.test(texto(w, '[data-ia-gpu]')), 'en nas-casa: hay NVIDIA pero falta el toolkit, lo avisa');
    const expo = $$(w, '[data-ia-instalar] [name=exposicion]');
    ok(expo.length === 2 && expo.every((x) => !x.checked), 'en otro equipo pregunta cómo se llega, sin nada elegido');
    const txtExpo = texto(w, '[data-ia-instalar] .ia-expo-f');
    ok(/Abierto en la red de casa/.test(txtExpo) && /sin contraseña/.test(txtExpo) && /Solo a través de Crewdeck/.test(txtExpo) && /SSH/.test(txtExpo), 'las dos opciones, con el riesgo de la red explicado');
    $(w, '[data-ia-instalar] [name=webui]').checked = true;
    $(w, '[data-ia-instalar] [name=mi_contrasena]').value = 'prueba1234';
    enviar(w, $(w, '[data-ia-instalar]'));
    await hasta(() => /Elige cómo llega Crewdeck/.test(texto(w, '[data-ia-instalar] .error')) && w.document.activeElement === expo[0], 'sin elegir no instala, y pone el foco en la primera opción');
    const radio = (v) => $$(w, '[data-ia-instalar] [name=exposicion]').find((x) => x.value === v);
    radio('crewdeck').checked = true; radio('crewdeck').dispatchEvent(new w.Event('change', { bubbles: true }));
    ok($(w, '[data-ia-instalar] [name=webui]').disabled && /Solo a través de Crewdeck/.test(texto(w, '[data-ia-webui-caja]')), 'con «Solo a través de Crewdeck» no se ofrece Open WebUI, y dice por qué');
    radio('red').checked = true; radio('red').dispatchEvent(new w.Event('change', { bubbles: true }));
    ok(!$(w, '[data-ia-instalar] [name=webui]').disabled && /abierto en la red/.test(texto(w, '[data-ia-webui-caja]')), 'con «Abierto en la red de casa» sí, en su puerto de la red');
    $(w, '[data-ia-instalar] [name=webui]').checked = true;
    $(w, '[data-ia-instalar] [name=mi_contrasena]').value = 'prueba1234';
    enviar(w, $(w, '[data-ia-instalar]'));
    await hasta(() => /Instalando Ollama/.test(aviso(w)) && servidor(w, 1), 'instalando');
    await hasta(() => /Revisando la GPU|Bajando Ollama|Arrancando|Esperando/.test(servidor(w, 1).querySelector('[data-ia-estado]').textContent) && /Instalando/.test(servidor(w, 1).querySelector('.chip').textContent), 'dice qué está haciendo («Instalando» y su fase)', 8000);
    await hasta(() => servidor(w, 1) && /Funcionando/.test(servidor(w, 1).querySelector('.chip').textContent), 'listo solo, sin recargar', 20000);
    const s2 = servidor(w, 1);
    ok(/Open WebUI/.test(s2.textContent) && s2.querySelector('.ia-webui a').getAttribute('href') === 'http://192.168.0.20:3080' && /administradora/.test(s2.textContent), 'enlace a Open WebUI en el equipo, con el aviso de la primera cuenta');
    ok(/Abierto en la red de casa/.test(s2.textContent) && /sin contraseña/.test(s2.textContent) && /Sin GPU/.test(s2.textContent) && /nas-casa/.test(s2.textContent), 'la tarjeta guarda la elección (abierto en la red) y dice que va sin GPU');
    ok(s2.querySelector('.ia-energia') && !servidor(w, 0).querySelector('.ia-energia'), 'encender y apagar solo en el de otro equipo, nunca en este servidor');
    const selA = s2.querySelector('[data-ia-apagar]');
    ok(selA.value === '0' && [...selA.options].map((o) => o.value).join(',') === '0,15,30,60', 'apagar tras N minutos: apagado por omisión; 15, 30 o 60');
    selA.value = '30'; selA.dispatchEvent(new w.Event('change', { bubbles: true }));
    await hasta(() => /se apagará tras 30 minutos/.test(aviso(w)), 'elegir 30 minutos lo guarda');

    console.log('Bajar un modelo');
    const f = () => servidor(w, 0).querySelector('[data-ia-bajar]');
    enviar(w, f());
    await hasta(() => /nombre de un modelo/.test(f().querySelector('.error').textContent), 'sin nombre no baja');
    f().querySelector('[data-ia-acc=sugerido][data-modelo="llama3.2:1b"]').click();
    ok(f().elements.modelo.value === 'llama3.2:1b' && w.document.activeElement === f().elements.modelo, 'un sugerido rellena el nombre');
    enviar(w, f());
    await hasta(() => /Bajando llama3\.2:1b/.test(aviso(w)) && hay(w, `${IA} .ia-bajando progress`), 'baja con su barra de avance');
    await hasta(() => /bajado/.test(texto(w, `${IA} [data-ia-bajando]`)) && /llama3\.2:1b/.test(texto(w, `${IA} .ia-modelos`)), 'termina solo y sale en la lista', 15000);

    console.log('Usar como agente');
    const usar = (m) => $$(w, `${IA} [data-ia-acc=usar]`).find((x) => x.dataset.modelo === m);
    usar('gemma3:4b').click();
    await hasta(() => hay(w, '[data-ia-usar] [name=nombre]'), 'el formulario de «Usar como agente»');
    ok($(w, '[data-ia-usar] [name=nombre]').value === 'Gemma3 4b' && w.document.activeElement === $(w, '[data-ia-usar] [name=nombre]'), 'propone un nombre y pone el foco en él');
    ok($$(w, '[data-ia-usar] [name=sala]').some((x) => x.value === String(sala.id) && /Taller/.test(x.parentNode.textContent)), 'deja elegir la sala');
    clic(w, '[data-ia-acc=cancelar-usar]');
    await hasta(() => !hay(w, '[data-ia-usar]') && w.document.activeElement === usar('gemma3:4b'), 'cancelar devuelve el foco al botón');
    usar('gemma3:4b').click();
    await hasta(() => hay(w, '[data-ia-usar]'), 'otra vez');
    $(w, '[data-ia-usar] [name=nombre]').value = 'Ge/mma';
    enviar(w, $(w, '[data-ia-usar]'));
    await hasta(() => /de 1 a 32 caracteres/.test(texto(w, '[data-ia-usar] .error')), 'un nombre malo no se envía');
    $(w, '[data-ia-usar] [name=nombre]').value = 'Gema';
    $$(w, '[data-ia-usar] [name=sala]').find((x) => x.value === String(sala.id)).checked = true;
    enviar(w, $(w, '[data-ia-usar]'));
    await hasta(() => /«Gema» ya es un agente y está en la sala/.test(aviso(w)), 'creado y en la sala');
    await hasta(() => /Lo usan: Gema \(gemma3:4b\)/.test(texto(w, `${IA} .ia-s`)), 'el servidor dice qué agentes lo usan');
    const r = await apiA('GET', '/api/salas');
    ok(r.datos.find((x) => x.id === sala.id).agentes.some((a) => a.nombre === 'Gema' && a.tipo === 'ollama'), 'en la API: está en la sala');

    console.log('Borrar y quitar con agente');
    const borrar = $$(w, `${IA} [data-ia-acc=borrar-modelo]`).find((x) => x.dataset.modelo === 'gemma3:4b');
    borrar.click();
    await hasta(() => /Lo usan estos agentes: Gema/.test(aviso(w)), 'borrar un modelo que usa un agente: no, y dice quién');
    clic(w, `${IA} .ia-s [data-ia-acc=quitar]`);
    await hasta(() => /Bórralos o cámbiales el Ollama/.test(aviso(w)), 'quitar un Ollama con agentes: no');
    w.__confirmar = false;
    $$(w, `${IA} .ia-s`)[1].querySelector('[data-ia-acc=quitar]').click();
    await espera(200);
    ok($$(w, `${IA} .ia-s`).length === 2, 'si no confirma, no se quita');
    w.__confirmar = true;
    $$(w, `${IA} .ia-s`)[1].querySelector('[data-ia-acc=quitar]').click();
    await hasta(() => $$(w, `${IA} .ia-s`).length === 1 && /modelos se quedan/.test(aviso(w)), 'quitar el instalado: avisa de que los modelos se quedan');

    console.log('El agente');
    await ir(w, 'agentes');
    const tarjeta = () => $$(w, 'article.ag').find((t) => /Gema/.test(t.textContent));
    await hasta(() => tarjeta(), 'sale en Agentes');
    const t = tarjeta();
    ok(t.querySelector('.ag-ic.bg-local use[href="#local"]') && /IA local \(Ollama\)/.test(t.textContent), 'con el icono local y «IA local (Ollama)»');
    ok(/gemma3:4b/.test(t.querySelector('.ag-local').textContent) && t.querySelector('.ag-local a').getAttribute('href') === '#/ajustes/ia-local', 'dice su modelo y su servidor, con enlace a IA local');
    ok(/Funcionando/.test(t.querySelector('.ag-estado').textContent) && !t.querySelector('[data-acc=apagar]') && !t.querySelector('[data-acc=vincular]') && t.querySelector('[data-acc=probar]') && /Sin cuenta/.test(t.textContent), 'funcionando, sin apagar ni vincular, con Probar y «Sin cuenta»');
    ok(/Ajustes → IA local/.test(texto(w, '.ag-barra')), 'la barra explica dónde se crean');
    t.querySelector('[data-acc=probar]').click();
    await hasta(() => /no gasta ninguna cuenta/.test(tarjeta().querySelector('.ag-panel').textContent), 'Probar: explica que no gasta cuenta');
    tarjeta().querySelector('[data-acc=ficha]').click();
    await hasta(() => tarjeta().querySelector('[data-fp=modelo]'), 'la ficha tiene la pestaña Modelo');
    ok(!tarjeta().querySelector('[data-fp=carpetas]') && !tarjeta().querySelector('[data-fp=vms]') && !tarjeta().querySelector('[data-fp-panel=vms]'), 'y no las de Carpetas y repos ni Máquinas virtuales');
    tarjeta().querySelector('[data-fp=modelo]').click();
    await hasta(() => tarjeta().querySelector('[data-form=modelo-ia] select'), 'elegir otro modelo');
    const s = tarjeta().querySelector('[data-form=modelo-ia] select');
    ok([...s.options].map((o) => o.value).join(',') === 'gemma3:4b,llama3.2:1b' && s.value === 'gemma3:4b', 'con los modelos de su Ollama y el suyo elegido');
    s.value = 'llama3.2:1b';
    enviar(w, tarjeta().querySelector('[data-form=modelo-ia]'));
    await hasta(() => /usa ahora llama3\.2:1b/.test(aviso(w)) && /llama3\.2:1b/.test(tarjeta().querySelector('.ag-local').textContent), 'cambiar el modelo');
    tarjeta().querySelector('[data-acc=borrar]').click();
    await hasta(() => /El modelo se queda en Ollama/.test(tarjeta().querySelector('.ag-panel').textContent), 'borrar explica que el modelo se queda');

    console.log('En la sala');
    await ir(w, 'chat/' + sala.id);
    await hasta(() => hay(w, '.ag-ic.bg-local use[href="#local"]'), 'en la sala sale con el icono local', 6000);
  } finally { p.kill(); }
}

async function caido() {
  const B = 'http://localhost:9052', p = await arrancarFalsa(9052, ['--listo', '--ia', '--ia-caido']);
  try {
    const w = await abrir(B, '#/ajustes/ia-local');
    await entrar(w, 'admin');
    await hasta(() => servidor(w, 0), 'IA local con un Ollama instalado');
    ok(/Sin conexión/.test(texto(w, `${IA} .ia-s .chip`)) && /No responde/.test(texto(w, `${IA} [data-ia-estado]`)) && !hay(w, `${IA} [data-ia-bajar]`), 'caído: «Sin conexión», lo explica y no deja bajar modelos');
    ok(!hay(w, `${IA} .ia-det`), 'el de este servidor ya está en la lista: no sale como encontrado');
    ok($(w, `${IA} .ia-webui a`) && $(w, `${IA} .ia-webui a`).getAttribute('href') === '#/app/7' && /Mis apps/.test(texto(w, `${IA} .ia-webui`)), 'Open WebUI de este servidor se abre por Mis apps (#/app/…), no por un puerto de la red');
    clic(w, '[data-ia-acc=abrir]');
    await hasta(() => hay(w, '[data-ia-instalar] select'), 'instalar en otro equipo');
    ok(!$$(w, '[data-ia-instalar] select option').some((o) => /este servidor/.test(o.textContent)), 'este servidor ya no se ofrece (ya tiene uno instalado)');
  } finally { p.kill(); }
}

async function remoto() {
  const B = 'http://localhost:9053', p = await arrancarFalsa(9053, ['--listo', '--ia-remoto', '--ia-sin-sudo']);
  try {
    const w = await abrir(B, '#/ajustes/ia-local');
    await entrar(w, 'admin');
    await hasta(() => servidor(w, 0), 'IA local con un Ollama en nas-casa');
    const s = () => servidor(w, 0);
    ok(/Solo a través de Crewdeck/.test(s().querySelector('.nota').textContent) && !/192\.168\.0\.20:11434/.test(s().querySelector('.nota').textContent), 'la tarjeta dice «Solo a través de Crewdeck», sin la dirección de la red');
    ok(/Túnel SSH cerrado/.test(texto(w, `${IA} .ia-expo`)) && /apagado/.test(texto(w, `${IA} .ia-expo`)) && s().querySelector('.ia-expo use[href="#i-candado"]'), 'el túnel está cerrado y dice por qué, con el candado');
    ok(/Sin conexión/.test(s().querySelector('.chip').textContent), 'sin conexión');
    ok(s().querySelector('[data-ia-mac]') && s().querySelector('[data-ia-acc=encender]').disabled, 'sin MAC: la pide, y «Encender» no se puede pulsar');
    const fm = () => s().querySelector('[data-ia-mac]');
    fm().elements.mac.value = 'aa:bb:cc';
    enviar(w, fm());
    await hasta(() => /aa:bb:cc:dd:ee:ff/.test(fm().querySelector('.error').textContent), 'una MAC mala no se guarda');
    fm().elements.mac.value = 'AA-BB-CC-DD-EE-01';
    enviar(w, fm());
    await hasta(() => /MAC guardada/.test(aviso(w)) && !s().querySelector('[data-ia-mac]'), 'MAC guardada (con guiones y mayúsculas, se normaliza)');
    ok(/aa:bb:cc:dd:ee:01/.test(s().textContent) && /Wake-on-LAN/.test(s().textContent) && /2 minutos y medio/.test(s().textContent), 'explica que lo enciende solo y cuánto espera');
    await hasta(() => !s().querySelector('[data-ia-acc=encender]').disabled && w.document.activeElement === s().querySelector('[data-ia-acc=encender]'), '«Encender» ya se puede pulsar y tiene el foco');
    const sel = s().querySelector('[data-ia-apagar]');
    sel.value = '15'; sel.dispatchEvent(new w.Event('change', { bubbles: true }));
    await hasta(() => !s().querySelector('[data-ia-apagar-error]').hidden && /sudo systemctl poweroff/.test(s().querySelector('[data-ia-apagar-error]').textContent), 'si no puede apagar sin contraseña: lo explica en la tarjeta');
    ok(s().querySelector('[data-ia-apagar]').value === '0' && /Arreglar/.test(s().querySelector('[data-ia-apagar-error]').textContent), 'vuelve a «No apagarlo solo» y dice cómo arreglarlo');
    w.__confirmar = false;
    s().querySelector('[data-ia-acc=encender]').click();
    await espera(200);
    ok(!/Wake-on-LAN, arrancará/.test(aviso(w)), 'Encender pide confirmación: si no, nada');
    w.__confirmar = true;
    s().querySelector('[data-ia-acc=encender]').click();
    await hasta(() => /aviso de encendido/.test(aviso(w)), 'Encender: manda el aviso');
    await hasta(() => /Encendiendo el equipo de la IA/.test(texto(w, `${IA} [data-ia-encendido]`)), 'la tarjeta dice «Encendiendo el equipo de la IA…»');
    await hasta(() => /Funcionando/.test(s().querySelector('.chip').textContent) && /Túnel SSH abierto/.test(texto(w, `${IA} .ia-expo`)), 'responde solo, sin recargar, por el túnel', 10000);
    ok(/qwen2\.5:7b/.test(texto(w, `${IA} .ia-modelos`)), 'y muestra sus modelos');
    s().querySelector('[data-ia-acc=apagar]').click();
    await hasta(() => hay(w, '[data-ia-apagar-f] [name=confirmar]') && w.document.activeElement === $(w, '[data-ia-apagar-f] [name=confirmar]'), 'Apagar pide escribir el nombre del equipo (con el foco ahí)');
    ok(/Telegram/.test(texto(w, '[data-ia-apagar-f]')), 'y avisa de que se dice por Telegram');
    enviar(w, $(w, '[data-ia-apagar-f]'));
    await hasta(() => /nombre del equipo/.test(texto(w, '[data-ia-apagar-f] .error')), 'vacío: no se manda');
    $(w, '[data-ia-apagar-f] [name=confirmar]').value = 'otro';
    enviar(w, $(w, '[data-ia-apagar-f]'));
    await hasta(() => /escribe el nombre del equipo \(nas-casa\)/.test(texto(w, '[data-ia-apagar-f] .error')), 'otro nombre: no lo apaga y dice cuál');
    $(w, '[data-ia-apagar-f] [name=confirmar]').value = 'NAS-casa';
    enviar(w, $(w, '[data-ia-apagar-f]'));
    await hasta(() => /nas-casa se está apagando/.test(aviso(w)) && !hay(w, '[data-ia-apagar-f]'), 'con su nombre: se apaga');
    await hasta(() => /Apagado desde Crewdeck/.test(texto(w, `${IA} [data-ia-encendido]`)) && /Sin conexión/.test(s().querySelector('.chip').textContent), 'la tarjeta lo dice');
    s().querySelector('[data-ia-acc=quitar]').click();
    await hasta(() => !servidor(w, 0) && /contenedores se quedaron allí/.test(aviso(w)), 'quitarlo con el equipo apagado: se quita y lo explica');
  } finally { p.kill(); }
}

(async () => {
  try { await principal(); console.log('Ollama caído'); await caido(); console.log('En otro equipo, solo a través de Crewdeck'); await remoto(); } catch (e) { console.error(e); fallos++; }
  console.log(`\n${fallos ? 'FALLOS: ' + fallos : 'TODO BIEN'} (${pasos} comprobaciones)`);
  process.exit(fallos ? 1 : 0);
})();
