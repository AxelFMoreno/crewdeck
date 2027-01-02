#!/usr/bin/env node
/* Servidor falso de Crewdeck para probar la interfaz sin el binario de Rust.
   Sigue el contrato de la API de PLAN-FASE1.md (hitos 1 y 2) y sirve la carpeta web/.
   Sin dependencias. Todo vive en memoria: al reiniciarlo vuelve al primer arranque.

   Uso:
     node pruebas/api-falsa.js [--puerto 8080] [--listo] [--totp] [--lento]
       --listo   salta el primer arranque: crea la cuenta admin / prueba1234 y dos sesiones
                 abiertas de ejemplo (móvil Android y Firefox en Windows)
       --totp    la cuenta ya tiene la verificación en dos pasos activa
   El código TOTP siempre es 123456 (al iniciar sesión, activar y desactivar). El QR es de
   adorno: no se puede escanear.
       --lento   retrasa cada respuesta de la API 600 ms (para ver los estados de carga)
       --falla   la primera preparación de cada agente termina en error (para probar Reintentar)
       --sin-docker  /api/docker responde 503 (Docker no disponible)
       --telefono  Crewdeck Lite: el servidor es un teléfono (capacidades en false y 501 en lo que pide una computadora)
   Tienda (S5a/S5b): pruebas/api-falsa-tienda.js (--tienda: ya agregada la de CasaOS, con Jellyfin instalada;
   --oficial: el equipo tiene tienda oficial y viene agregada, S5c).
   Docker (fase 2): contenedores, imágenes, volúmenes, redes y proyectos compose falsos en
   pruebas/api-falsa-docker.js (registros en vivo con una línea por segundo).
   Terminal (S2b): pase con la contraseña (o el TOTP con --totp) y WebSocket con un intérprete
   de juguete en pruebas/api-falsa-terminal.js (--terminal-cae corta sin «fin»).
   Equipos (S4a): vincular, probar, quitar y su terminal en pruebas/api-falsa-equipos.js (la
   dirección provoca los errores del contrato; --sin-ssh: este servidor no acepta SSH).
   Monitoreo (fase 4, M1–M7): pruebas/api-falsa-monitoreo.js (--monitoreo: equipos de ejemplo con avisos;
   --sin-upsc: sin nut-client; --sin-telegram: el vigilante responde 409).
   Android y monitor (fase 5, A2/A3): pruebas/api-falsa-android.js (--android: teléfonos para emparejar,
   conectar y por USB; con --monitoreo además «tablet-sala» con el monitor; --sin-adb: sin adb).
   Mis apps y avisos emergentes (fase 5): pruebas/api-falsa-accesos.js (--accesos: con ejemplos y una app de
   mentira en el puerto siguiente; --avisos: avisos activados; --sin-dominio-apps: abrir responde 409).
   Telegram (E4): pruebas/api-falsa-telegram.js (--telegram: bot puesto; --telegram-vinculado: y tu chat; --telegram-caido).
   Despliegues (X5): pruebas/api-falsa-despliegues.js (--despliegues, --despliegues-fuera, --despliegues-lento).
   Tareas programadas (encargo 51): pruebas/api-falsa-tareas.js (--tareas).
   IA local (encargo 64): pruebas/api-falsa-ia-local.js (--ia, --ia-detectado, --ia-gpu, --ia-caido).
   Nubes y copias (encargo 53): pruebas/api-falsa-nubes.js (--nubes, --sin-rclone, --sin-ayudante).
   Crewdeck Chat (encargo 52): pruebas/api-falsa-chat.js (--por-chat, --pin, --tunel-chat); /chat sirve la app.
   Máquinas virtuales (fase 6): pruebas/api-falsa-vms.js (--vms, --vms-vacia, --vms-sin-virt).
   Sedes (4b): pruebas/api-falsa-sedes.js (--sedes con --vpn, --sede, --sede-caida).
   Acceso desde fuera (X4): pruebas/api-falsa-tunel.js (--sin-cloudflared, --tunel, --tunel-abierto, --tunel-sin-conexion, --tunel-caido).
   Agentes (hito 4): con --listo ya existen «Eco 1» (funcionando) y «Claude A» (sin vincular).
   Preparar un agente tarda unos 10 s con líneas de construcción falsas. El token para
   vincular debe empezar por sk-ant-oat; el tipo claude responde texto inventado.
   Hito 5: topes de uso con pausa, reglas (generales y por agente) y carpetas para agentes,
   sobre un árbol de carpetas inventado (/srv/datos, /srv/pixel-prueba, /home/lucas…).
   El eco entiende «!ls <ruta>» y «!tocar <ruta>» como el de verdad. Con --listo, «Eco 1»
   ya tiene 4 turnos y existe la carpeta «documentos» (sin permiso de escritura para el grupo).
   Hito 6: memoria compartida (archivos .md con historial y pendientes con fechas relativas a
   hoy) y repositorios (clonar tarda unos 2,5 s; una dirección que contenga «privado» falla
   sin token). Con --listo existen «crewdeck» (con servidor, token, Eco 1 con acceso y una
   rama sin subir) y «notas» (solo local).
   Hito 7: chat. Con --listo existen las salas «Casa» (Eco 1 y Claude A, 115 mensajes con imagen,
   PDF y .glb adjuntos) y «Pruebas del eco». El eco tarda ~1,2 s y repite lo que recibe; Claude A
   (sin vincular) deja un aviso del sistema. Para ver la pausa, crea «Eco 2» y escribe
   «@Eco 1 @Eco 2 hola»: se responden entre sí hasta el tope de turnos seguidos.
   El código de primer arranque sale en la consola (o fíjalo con CODIGO=...). */
'use strict';
const http = require('http');
const fs = require('fs');
const path = require('path');
const crypto = require('crypto');

const args = process.argv.slice(2);
const opcion = (n) => args.includes('--' + n);
const valor = (n, def) => { const i = args.indexOf('--' + n); return i >= 0 && args[i + 1] ? args[i + 1] : def; };
const PUERTO = Number(valor('puerto', process.env.PUERTO || 8080));
const WEB = path.resolve(__dirname, '..', 'web');
const VERSION = '0.1.0-falsa';
const TEMAS = ['terracota', 'pizarra', 'bosque', 'medianoche', 'claro', 'automatico'];
const TOTP_FIJO = '123456';
const CODIGO = (process.env.CODIGO || crypto.randomBytes(4).toString('hex').toUpperCase().slice(0, 6)).toUpperCase();

// ---- Estado en memoria ----
const E = { sig_usuario: 1, primer_arranque: true, nombre_equipo: 'crewdeck-vm', idioma: process.argv.includes('--ingles') ? 'en' : 'es', modo: null, usuarios: new Map(), sesiones: new Map() };
const ahora = () => Math.floor(Date.now() / 1000);
const DURACION = 30 * 86400;
const USUARIO_OK = /^[A-Za-z0-9._-]{3,32}$/;
const hash = (c, sal) => crypto.scryptSync(c, sal, 32).toString('hex');
function crearUsuario(usuario, contrasena, extra) {
  const sal = crypto.randomBytes(8).toString('hex');
  const u = { id: E.sig_usuario++, usuario, sal, hash: hash(contrasena, sal), rol: 'administrador', tema: 'terracota', menu_plegado: false, totp_activo: false, creado: ahora(), ...extra };
  E.usuarios.set(usuario, u);
  return u;
}
// ---- Agentes (hito 4) ----
// Modelo y esfuerzo por motor (como motores.rs: MODELOS y ESFUERZOS).
const ELECCION_OP = { claude: [['fable', 'opus', 'sonnet', 'haiku'], ['low', 'medium', 'high', 'xhigh', 'max']], gemini: [['auto', 'pro', 'flash', 'flash-lite'], []], codex: [[], ['minimal', 'low', 'medium', 'high', 'xhigh']], antigravity: [[], ['none', 'low', 'medium', 'high', 'xhigh', 'max']], deepseek: [['deepseek-flash', 'deepseek-v4-pro'], ['low', 'medium', 'high', 'xhigh', 'max']], muse: [['muse-spark-1.3', 'muse-spark-1.2', 'muse-wonder-1.0', 'muse-ember-1.1'], ['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max', 'ultra']] };
// Tamaño de contexto (como motores.rs: CONTEXTOS y CONTEXTO_NORMAL).
const CONTEXTOS = { claude: ['100k', '150k', '200k'], codex: ['100k', '150k', '200k'], ollama: ['8k', '16k', '32k'] };
const contextosDe = (tipo) => CONTEXTOS[tipo] || [];
const contextoONormal = (tipo, v) => (contextosDe(tipo).includes(v) ? v : contextosDe(tipo).includes('150k') ? '150k' : '');
const opcionesDe = (tipo) => ({ ...(ELECCION_OP[tipo] ? { modelos: ELECCION_OP[tipo][0], esfuerzos: ELECCION_OP[tipo][1] } : { modelos: null, esfuerzos: [] }), contextos: contextosDe(tipo) });
// El que vale en una sala: el del agente en la sala, el de la sala para todos, el de su ficha o el normal.
function contextoPara(s, a) {
  const l = contextosDe(a.tipo), cs = s.contexto || {};
  const vale = (v) => (typeof v === 'string' && l.includes(v) ? v : null);
  return vale((cs.agentes || {})[a.id]) || vale(cs.todos) || contextoONormal(a.tipo, (a.eleccion || {}).contexto || '');
}
const TIPOS_AGENTE = [{ tipo: 'claude', nombre: 'Claude Code', vincular: true, maneras: ['cuenta'], cuenta: 'cuenta de Claude', donde_clave: null, pegar_codigo: true },
  { tipo: 'eco', nombre: 'Agente de prueba (eco)', vincular: false, maneras: [], cuenta: 'cuenta de Claude', donde_clave: null, pegar_codigo: true },
  // 63: Gemini CLI y Codex, con su cuenta o una clave de API.
  { tipo: 'gemini', nombre: 'Gemini CLI', vincular: true, maneras: ['cuenta', 'clave'], cuenta: 'cuenta de Google', donde_clave: 'https://aistudio.google.com/apikey', pegar_codigo: true },
  { tipo: 'codex', nombre: 'Codex (ChatGPT)', vincular: true, maneras: ['cuenta', 'clave'], cuenta: 'cuenta de ChatGPT', donde_clave: 'https://platform.openai.com/api-keys', pegar_codigo: false },
  // 63b: OpenCode, con un proveedor y su clave.
  { tipo: 'opencode', nombre: 'OpenCode', vincular: true, maneras: ['clave'], cuenta: 'proveedor', donde_clave: '', pegar_codigo: false, proveedores: [
    { id: 'anthropic', nombre: 'Anthropic (Claude)', donde_clave: 'https://console.anthropic.com/settings/keys', ejemplo: 'claude-sonnet-5-5', prefijo: 'sk-ant-', modelos: ['claude-sonnet-5-5', 'claude-opus-5-5', 'claude-haiku-5-5', 'claude-fable-5-2'] },
    { id: 'openai', nombre: 'OpenAI', donde_clave: 'https://platform.openai.com/api-keys', ejemplo: 'gpt-5', prefijo: 'sk-', modelos: ['gpt-5', 'gpt-5-mini', 'gpt-5-codex'] },
    { id: 'google', nombre: 'Google (Gemini)', donde_clave: 'https://aistudio.google.com/apikey', ejemplo: 'gemini-2.5-pro', prefijo: 'AIza', modelos: ['gemini-2.5-pro', 'gemini-2.5-flash'] },
    { id: 'openrouter', nombre: 'OpenRouter', donde_clave: 'https://openrouter.ai/keys', ejemplo: 'anthropic/claude-sonnet-5-5', prefijo: 'sk-or-', modelos: ['anthropic/claude-sonnet-5-5', 'openai/gpt-5', 'google/gemini-2.5-pro', 'deepseek/deepseek-flash', 'deepseek/deepseek-v4-pro'] },
    { id: 'deepseek', nombre: 'DeepSeek', donde_clave: 'https://platform.deepseek.com/api_keys', ejemplo: 'deepseek-flash', prefijo: 'sk-', modelos: ['deepseek-flash', 'deepseek-v4-pro'] },
    { id: 'meta', nombre: 'Meta (Muse)', donde_clave: 'https://dev.meta.ai', ejemplo: 'muse-spark-1.1', prefijo: '', modelos: ['muse-spark-1.2', 'muse-spark-1.1'] }] },
  // 63c: Antigravity, con clave de AI Studio o con la suscripción (enlace y código de Google).
  { tipo: 'antigravity', nombre: 'Antigravity', vincular: true, maneras: ['cuenta', 'clave'], cuenta: 'cuenta de Google (suscripción de Antigravity)', donde_clave: 'https://aistudio.google.com/app/api-keys', pegar_codigo: true, proveedores: null },
  { tipo: 'deepseek', nombre: 'DeepSeek Claude Code', vincular: true, maneras: ['clave'], cuenta: 'clave de DeepSeek', donde_clave: 'https://platform.deepseek.com/api_keys', pegar_codigo: true, proveedores: null },
  { tipo: 'claude-local', nombre: 'IA local Claude Code', vincular: true, maneras: ['local'], cuenta: 'IA local', donde_clave: null, pegar_codigo: true, proveedores: null },
  { tipo: 'muse', nombre: 'Muse Code (Meta)', vincular: true, maneras: ['cuenta', 'clave'], cuenta: 'cuenta de Meta', donde_clave: 'https://dev.meta.ai', pegar_codigo: false, proveedores: null }];
const AG = { lista: [], sig: 1 };
globalThis.AGENTES_FALSOS = AG.lista; // para «Agentes» de un contenedor (api-falsa-docker.js)
const LINEAS_FALSAS = ['Step 1/6 : FROM debian:bookworm-slim', ' ---> 6f1a2b3c4d5e', 'Step 2/6 : RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl git',
  'Get:1 http://deb.debian.org/debian bookworm InRelease [151 kB]', 'Get:2 http://deb.debian.org/debian bookworm/main amd64 Packages [8792 kB]', 'Setting up ca-certificates (20230311) ...',
  'Step 3/6 : RUN useradd -m -u 1500 -s /bin/bash agente', ' ---> Running in 0a9b8c7d6e5f', 'Step 4/6 : RUN npm install -g @anthropic-ai/claude-code', 'added 3 packages in 9s',
  'Step 5/6 : USER agente', 'Step 6/6 : CMD ["sleep", "infinity"]', 'Successfully built 1c2d3e4f5a6b', 'Creando el contenedor…'];
function agenteNuevo(nombre, tipo, extra = {}) {
  return { id: AG.sig++, nombre, tipo, estado: 'preparando', token: null, respondiendo: false, creado: ahora(), ultima_respuesta: null, preguntas: 0, coste_usd: 0, prep: null, fallos: 0,
    reglas: '', topes: { tope_5h: null, tope_semana: null, tope_dia: null, tope_usd_mes: null, al_tope: 'pausar' }, turnos: [], ...extra };
}
// ---- Hito 5: uso, topes y pausa (como datos.rs: 5 h y 7 días móviles; día y mes desde medianoche) ----
const H5 = 5 * 3600, SEMANA = 7 * 86400;
const inicioDia = () => { const d = new Date(); d.setHours(0, 0, 0, 0); return Math.floor(d / 1000); };
const inicioMes = () => { const d = new Date(); d.setHours(0, 0, 0, 0); d.setDate(1); return Math.floor(d / 1000); };
function usoDe(a) {
  const t = ahora(), ok = a.turnos.filter((x) => !x.error);
  return { turnos_5h: ok.filter((x) => x.t > t - H5).length, turnos_semana: ok.filter((x) => x.t > t - SEMANA).length,
    turnos_dia: ok.filter((x) => x.t >= inicioDia()).length, usd_mes: Math.round(ok.filter((x) => x.t >= inicioMes()).reduce((s, x) => s + x.usd, 0) * 1e6) / 1e6 };
}
function pausaDe(a) {
  const t = a.topes, u = usoDe(a), ok = a.turnos.filter((x) => !x.error).map((x) => x.t).sort((x, y) => x - y);
  // En una ventana móvil se libera cuando sale de ella el turno que hace pasar el tope.
  const libre = (ventana, tope, n) => { const en = ok.filter((x) => x > ahora() - ventana); return (en[Math.max(0, n - tope)] || ahora()) + ventana; };
  const manana = () => { const d = new Date(); d.setHours(24, 0, 0, 0); return Math.floor(d / 1000); };
  const mesSig = () => { const d = new Date(); d.setHours(0, 0, 0, 0); d.setDate(1); d.setMonth(d.getMonth() + 1); return Math.floor(d / 1000); };
  if (t.tope_5h && u.turnos_5h >= t.tope_5h) return [`Llegó a su tope de ${t.tope_5h} turnos en 5 horas`, libre(H5, t.tope_5h, u.turnos_5h)];
  if (t.tope_dia && u.turnos_dia >= t.tope_dia) return [`Llegó a su tope de ${t.tope_dia} turnos al día`, manana()];
  if (t.tope_semana && u.turnos_semana >= t.tope_semana) return [`Llegó a su tope de ${t.tope_semana} turnos en 7 días`, libre(SEMANA, t.tope_semana, u.turnos_semana)];
  if (t.tope_usd_mes && u.usd_mes >= t.tope_usd_mes) return [`Llegó a su gasto máximo del mes (${t.tope_usd_mes.toFixed(2)} USD)`, mesSig()];
  return null;
}
// ---- Hito 5: carpetas del servidor (árbol inventado) ----
const FS = {
  '/': ['bin', 'etc', 'home', 'mnt', 'srv', 'usr', 'var'], '/bin': [], '/etc': ['docker', 'ssh'], '/etc/docker': [], '/etc/ssh': [], '/usr': ['lib', 'share'], '/usr/lib': [], '/usr/share': [],
  '/var': ['lib', 'log'], '/var/lib': ['crewdeck', 'docker'], '/var/lib/crewdeck': [], '/var/lib/docker': [], '/var/log': [],
  '/home': ['lucas'], '/home/lucas': ['Descargas', 'Documentos', 'proyectos'], '/home/lucas/Descargas': [], '/home/lucas/Documentos': [], '/home/lucas/proyectos': ['crewdeck', 'mooi'],
  '/home/lucas/proyectos/crewdeck': [], '/home/lucas/proyectos/mooi': [], '/mnt': ['nas'], '/mnt/nas': ['respaldos'], '/mnt/nas/respaldos': [],
  '/srv': ['datos', 'pixel-prueba'], '/srv/datos': ['documentos', 'fotos', 'peliculas', 'proyectos'], '/srv/datos/documentos': [], '/srv/datos/fotos': ['2025', '2026'],
  '/srv/datos/fotos/2025': [], '/srv/datos/fotos/2026': [], '/srv/datos/peliculas': [], '/srv/datos/proyectos': [], '/srv/pixel-prueba': ['escritura', 'lectura'],
  '/srv/pixel-prueba/escritura': [], '/srv/pixel-prueba/lectura': [],
};
const NO_ESCRIBIBLES = ['/srv/datos/documentos', '/srv/datos/peliculas', '/srv/pixel-prueba/lectura', '/mnt/nas/respaldos'];
const PROHIBIDAS = ['/etc', '/proc', '/sys', '/dev', '/boot', '/run', '/var/run', '/root', '/usr', '/bin', '/sbin', '/lib', '/lib64', '/snap', '/var/lib/docker', '/var/lib/containerd', '/var/lib/crewdeck', '/var/log'];
const dentroDe = (r, base) => r === base || r.startsWith(base === '/' ? '/' : base + '/');
function normalizar(r) {
  if (typeof r !== 'string' || !r.trim().startsWith('/')) return null;
  const partes = [];
  for (const x of r.trim().split('/')) { if (!x || x === '.') continue; if (x === '..') partes.pop(); else partes.push(x); }
  return '/' + partes.join('/');
}
function validarRuta(r) {
  if (typeof r !== 'string' || !r.trim().startsWith('/')) return 'La ruta debe empezar con /';
  const n = normalizar(r);
  if (!(n in FS)) return 'Esa carpeta no existe o Crewdeck no puede verla';
  if (n === '/home') return 'No se puede dar /home entero: elige una carpeta dentro';
  if (PROHIBIDAS.some((x) => dentroDe(n, x) || dentroDe(x, n))) return 'Esa carpeta es del sistema y no se puede dar a los agentes';
  return null;
}
const CARP = { lista: [], sig: 1 };
function vistaCarpetas() {
  return [...CARP.lista].sort((x, y) => x.nombre.localeCompare(y.nombre)).map((c) => ({ id: c.id, nombre: c.nombre, ruta: c.ruta, destino: '/carpetas/' + c.nombre,
    existe: c.ruta in FS, escribible: !NO_ESCRIBIBLES.includes(c.ruta),
    agentes: [...c.agentes].map(([id, permiso]) => ({ agente: id, nombre: (AG.lista.find((a) => a.id === id) || {}).nombre || '', permiso })).sort((x, y) => x.nombre.localeCompare(y.nombre)) }));
}
const montajesDe = (a) => CARP.lista.filter((c) => c.agentes.has(a.id)).sort((x, y) => x.nombre.localeCompare(y.nombre));
// Recrear el contenedor tarda un poco (como en el núcleo).
const recrear = () => new Promise((ok) => setTimeout(ok, 1200));
function ecoComando(a, texto) {
  const m = /^!(ls|tocar) (.+)$/s.exec(texto);
  if (!m) return null;
  const r = normalizar(m[2]) || m[2];
  const c = montajesDe(a).find((x) => dentroDe(r, '/carpetas/' + x.nombre));
  if (m[1] === 'ls') {
    if (!c && !dentroDe(r, '/home/agente/trabajo')) return { texto: `ls: cannot access '${m[2]}': No such file or directory`, error: true };
    return { texto: `total 12\ndrwxr-xr-x 2 1500 1500 4096 Dec 16 08:40 .\ndrwxr-xr-x 4 root root 4096 Dec 16 08:40 ..\n-rw-r--r-- 1 1000 1000   58 Dec 16 08:40 leeme.txt`, error: false };
  }
  if (!c) return { texto: `touch: cannot touch '${m[2]}': No such file or directory`, error: true };
  if (c.agentes.get(a.id) === 'ro') return { texto: `touch: cannot touch '${m[2]}': Read-only file system`, error: true };
  if (NO_ESCRIBIBLES.includes(c.ruta)) return { texto: `touch: cannot touch '${m[2]}': Permission denied`, error: true };
  return { texto: 'escrito', error: false };
}
const PLANTILLA_REGLAS = `- Responde en el idioma de quien te escribe, con trato cercano.
- Nunca abras ni leas archivos \`.env*\`, bases de datos (\`*.db\`, \`*.sqlite*\`), llaves (\`*.key\`, \`*.pem\`) ni archivos de configuración con claves.
- Nunca muestres ni copies tokens, contraseñas ni credenciales, tampoco los tuyos.
- Lo destructivo (borrar datos, formatear, reescribir el historial de git) se consulta antes.
- Antes de modificar algo de producción, haz un respaldo y dilo.
- Al terminar, di qué archivos modificaste.
`;
const REGLAS = { texto: null };
// ---- Hito 6: memoria compartida y repositorios ----
const fechaDias = (d) => { const f = new Date(Date.now() + d * 86400000); return `${f.getFullYear()}-${String(f.getMonth() + 1).padStart(2, '0')}-${String(f.getDate()).padStart(2, '0')}`; };
const MEM = new Map();
const MEMH = { sig: 1, todo: [] };
function memGuardar(ruta, texto, quien, cuando = ahora()) {
  const h = { id: (0x1a2b3c + MEMH.sig++ * 7919).toString(16).slice(0, 7), momento: cuando, mensaje: `${quien}: ${ruta}` };
  const prev = MEM.get(ruta);
  MEM.set(ruta, { texto, modificado: cuando, hist: [h, ...(prev ? prev.hist : [])].slice(0, 50) });
  MEMH.todo.unshift(h); MEMH.todo.length = Math.min(MEMH.todo.length, 50);
}
function memPlantilla() {
  const t = ahora() - 3 * 86400;
  memGuardar('LEEME.md', `# Memoria compartida\n\nEsta carpeta la ven **todos los agentes** en \`/memoria\`. Escribe aquí lo que deben saber:\n\n- \`pendientes.md\`: tareas con fecha (\`- [ ] AAAA-MM-DD texto\`).\n- \`decisiones.md\`: lo que ya se decidió y por qué.\n- \`equipos.md\`: equipos y servicios de la casa.\n- \`proyectos/\`: una ficha por proyecto.\n\nSe guarda sola cada 15 minutos y cada vez que cambias algo desde la web.\n`, 'Plantilla', t);
  memGuardar('pendientes.md', `# Pendientes\n\n- [ ] ${fechaDias(-2)} Renovar el certificado del NAS\n- [ ] ${fechaDias(0)} Revisar los respaldos de la noche\n- [ ] ${fechaDias(2)} Probar la subida de ramas con Forgejo\n- [ ] ${fechaDias(5)} Actualizar la ficha de Crewdeck\n- [ ] ${fechaDias(20)} Cambiar el disco de 2 TB\n- [x] ${fechaDias(-6)} Instalar la VM de pruebas\n`, 'Plantilla', t);
  memGuardar('decisiones.md', `# Decisiones\n\n| Fecha | Decisión | Por qué |\n|---|---|---|\n| ${fechaDias(-10)} | Los agentes no suben ramas por su cuenta | Subir lo aprueba una persona desde la web |\n| ${fechaDias(-4)} | Memoria en Markdown | Se lee igual en la web, en Git y para los agentes |\n\n> Antes de cambiar algo ya decidido, pregunta.\n`, 'Plantilla', t);
  memGuardar('equipos.md', `# Equipos\n\n## Servidor\n\n- **Crewdeck**: \`http://192.168.100.243:8080\`\n- Discos: 2 x 2 TB en espejo\n\n## Red\n\n1. Router en la sala.\n2. Switch en el estudio.\n\nMás datos en [la guía de Crewdeck](https://example.com/crewdeck).\n`, 'Plantilla', t);
  memGuardar('proyectos/crewdeck.md', `# Crewdeck\n\n## Estado\n\nHito 6 en pruebas: memoria y repositorios.\n\n\`\`\`sh\ngit pull\ncargo build --release\n\`\`\`\n\n- [x] Hito 5\n- [ ] Hito 6\n`, 'Claude A', t + 7200);
  memGuardar('proyectos/notas/ideas.md', `# Ideas\n\n- Un tablero de pendientes.\n- *Atajos* de teclado en el editor.\n`, 'Eco 1', t + 9000);
}
memPlantilla();
function memPendientes() {
  const hoy = fechaDias(0), lim = fechaDias(7);
  const m = MEM.get('pendientes.md');
  if (!m) return [];
  return m.texto.split('\n').map((l) => l.trim()).filter((l) => l.startsWith('- [ ]')).map((l) => l.slice(5).trim())
    .filter((r) => /^\d{4}-\d{2}-\d{2}/.test(r) && r.slice(0, 10) <= lim).map((r) => (r.slice(0, 10) < hoy ? '[vencido] ' : '') + r.slice(0, 300)).slice(0, 30);
}
function memRuta(r) {
  const rel = String(r || '').trim().replace(/^\/+/, '');
  if (!rel || rel.length > 300 || !rel.split('/').every((c) => c && c !== '.' && c !== '..' && !c.startsWith('.')) || !/\.(md|txt)$/.test(rel)) return null;
  return rel;
}
const REPOS = { lista: [], sig: 1 };
const AUTORES = ['Claude A', 'Eco 1', 'lucas'];
function commitsFalsos(n, base) {
  const msgs = ['Arregla el cálculo de topes', 'Añade la ficha del agente', 'Documenta la memoria compartida', 'Primer commit', 'Ajusta estilos del modo claro', 'Pruebas del explorador de carpetas'];
  return Array.from({ length: n }, (_, i) => ({ id: crypto.randomBytes(4).toString('hex').slice(0, 7), momento: base - i * 5400 - i * i * 3600, autor: AUTORES[i % AUTORES.length], mensaje: msgs[i % msgs.length] }));
}
function vistaRepos() {
  return [...REPOS.lista].sort((x, y) => x.nombre.localeCompare(y.nombre)).map((r) => ({ id: r.id, nombre: r.nombre, url: r.url, remoto: !!r.url, tiene_token: !!r.token,
    destino: '/repos/' + r.nombre, agentes: [...r.agentes].map((id) => AG.lista.find((a) => a.id === id)).filter(Boolean).map((a) => ({ agente: a.id, nombre: a.nombre })),
    sin_subir: [...r.sin_subir], commits: r.commits.slice(0, 10) }));
}
const URL_OK = (u) => { try { const x = new URL(u); return (x.protocol === 'https:' || (x.protocol === 'http:' && /^(192\.168\.|10\.|127\.|localhost)/.test(x.hostname))) && !x.username && !x.password && x.pathname.length > 1; } catch (e) { return false; } };

function vistaAgente(a) {
  const v = { id: a.id, nombre: a.nombre, tipo: a.tipo, tipo_nombre: (TIPOS_AGENTE.find((t) => t.tipo === a.tipo) || {}).nombre || '', estado: a.estado,
    vinculado: a.estado === 'funcionando' && (a.tipo === 'eco' || !!a.local || !!a.token || !!a.ia_local), ia_local: a.ia_local || null, respondiendo: a.respondiendo, creado: a.creado,
    ultima_respuesta: a.ultima_respuesta, preguntas: a.preguntas, coste_usd: Math.round(a.coste_usd * 1e6) / 1e6, tokens: a.tokens || 0,
    reglas: a.reglas, topes: { ...a.topes }, eleccion: { ...(a.eleccion || { modelo: '', esfuerzo: '' }) }, icono: a.icono || null, uso: usoDe(a), repos: REPOS.lista.filter((r) => r.agentes.has(a.id)).sort((x, y) => x.nombre.localeCompare(y.nombre)).map((r) => ({ nombre: r.nombre, destino: '/repos/' + r.nombre })), carpetas: montajesDe(a).map((c) => ({ nombre: c.nombre, destino: '/carpetas/' + c.nombre, solo_lectura: c.agentes.get(a.id) === 'ro' })) };
  const p = pausaDe(a);
  v.pausa = p ? { motivo: p[0], reanuda: p[1], accion: a.topes.al_tope } : null;
  if (a.estado === 'preparando' || a.estado === 'error') v.preparacion = a.prep || { construyendo: false, error: null, ultimas_lineas: [] };
  // IA local (encargo 64): sin contenedor; su estado es si su Ollama responde.
  if (a.local) Object.assign(v, { tipo_nombre: 'IA local (Ollama)', local: { ...a.local }, estado: IAL.estadoAgente(a), vinculado: true });
  return v;
}
// Simula la construcción de la imagen: una línea por segundo durante unos 10 s.
function preparar(a) {
  a.estado = 'preparando';
  a.prep = { construyendo: true, error: null, ultimas_lineas: [] };
  const fallar = opcion('falla') && a.fallos === 0;
  let i = 0;
  const paso = () => {
    if (!AG.lista.includes(a)) return;
    if (fallar && i === 5) {
      a.fallos++;
      a.estado = 'error';
      a.prep = { construyendo: false, error: 'No se pudo construir la imagen: E: Unable to fetch some archives, maybe run apt-get update', ultimas_lineas: a.prep.ultimas_lineas };
      return;
    }
    if (i >= LINEAS_FALSAS.length) { a.estado = 'funcionando'; a.prep = null; return; }
    a.prep.ultimas_lineas = [...a.prep.ultimas_lineas, LINEAS_FALSAS[i++]].slice(-8);
    setTimeout(paso, 10000 / LINEAS_FALSAS.length);
  };
  paso();
}
if (opcion('listo')) {
  E.primer_arranque = false;
  crearUsuario('admin', 'prueba1234', { totp_activo: opcion('totp') });
  // --usuarios: más cuentas para probar los roles (S4d). Todas con la contraseña prueba1234.
  if (opcion('usuarios')) {
    crearUsuario('marta', 'prueba1234', { creado: ahora() - 20 * 86400, totp_activo: true });
    crearUsuario('lucia', 'prueba1234', { rol: 'miembro', creado: ahora() - 9 * 86400 });
    crearUsuario('pepe', 'prueba1234', { rol: 'invitado', creado: ahora() - 2 * 86400 });
    abrirSesion('lucia', '192.168.0.51', 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) Firefox/133.0', ahora() - 86400, ahora() - 5 * 3600);
  }
  const t = ahora();
  abrirSesion('admin', '192.168.0.42', 'Mozilla/5.0 (Linux; Android 14; SM-S918B) AppleWebKit/537.36 (KHTML, like Gecko) SamsungBrowser/26.0 Chrome/122.0.0.0 Mobile Safari/537.36', t - 3 * 86400, t - 2 * 3600);
  AG.lista.push(agenteNuevo('Eco 1', 'eco', { estado: 'funcionando', creado: t - 2 * 86400, ultima_respuesta: t - 3 * 3600, preguntas: 4,
    turnos: [t - 30 * 3600, t - 26 * 3600, t - 4 * 3600, t - 3 * 3600].map((x) => ({ t: x, usd: 0, error: false })) }));
  CARP.lista.push({ id: CARP.sig++, nombre: 'documentos', ruta: '/srv/datos/documentos', agentes: new Map() });
  AG.lista.push(agenteNuevo('Claude A', 'claude', { estado: 'funcionando', creado: t - 86400,
    // Panel de consumo: lo que guarda chat.rs del último turno de Claude (ventanas de la cuenta, contexto…).
    consumo: { motor: 'claude', modelo: 'claude-opus-5-5', version: '2.1.358', ventanas: { five_hour: { uso: 0.54, reinicia: t + 7800, estado: 'allowed' }, seven_day: { uso: 0.93, reinicia: t + 3 * 86400, estado: 'allowed' } },
      contexto: { usados: 78000, maximo: 1000000, tope: 150000 }, subagentes: ['claude', 'Explore', 'Plan'], ultimo: { usd: 41.28, ms: 46600, pasos: 4, salida: 1900 }, momento: t - 600, token_caduca: t + 21 * 86400 + 3 * 3600 + 120, limite: 'allowed_warning', uso_extra: false } }));
  abrirSesion('admin', '192.168.0.57', 'Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:133.0) Gecko/20100101 Firefox/133.0', t - 9 * 86400, t - 4 * 86400);
  REPOS.lista.push({ id: REPOS.sig++, nombre: 'crewdeck', url: 'http://192.168.0.33:3000/equipo/crewdeck.git', token: true, agentes: new Set([AG.lista[0].id]), sin_subir: ['ana/memoria-ui', 'main'], commits: commitsFalsos(8, t - 1800) });
  REPOS.lista.push({ id: REPOS.sig++, nombre: 'notas', url: null, token: false, agentes: new Set(), sin_subir: [], commits: commitsFalsos(2, t - 5 * 86400) });
}

// ---- Hito 7: chat (salas, turnos, SSE, adjuntos, exportar e importar) ----
// Como chat.rs: sin destinatario responde el primer agente; @Nombre (con o sin espacios) despierta
// a ese agente; tras max_seguidos turnos seguidos entre agentes la sala se pausa. El eco repite
// lo que recibe (como el de verdad), así que «@Eco 1 @Eco 2 hola» provoca un ida y vuelta.
const CH = { salas: [], sig: 1, msgs: [], msig: 1, adj: new Map(), subs: new Map(), pensando: new Map(), pend: new Set(), corriendo: new Set() };
const MIMES = { png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', gif: 'image/gif', webp: 'image/webp', svg: 'image/svg+xml', pdf: 'application/pdf', txt: 'text/plain', md: 'text/markdown',
  json: 'application/json', glb: 'model/gltf-binary', stl: 'model/stl', zip: 'application/zip', html: 'text/html', js: 'text/javascript', csv: 'text/csv', mp3: 'audio/mpeg', mp4: 'video/mp4' };
const extDe = (n) => { const m = /\.([A-Za-z0-9]{1,10})$/.exec(n); return m ? m[1].toLowerCase() : ''; };
const mimeDe = (n) => MIMES[extDe(n)] || 'application/octet-stream';
const nombreArchivo = (n) => { const x = [...String(n || '')].filter((c) => c >= ' ' && c !== '/' && c !== '\\').slice(0, 200).join('').trim(); return x || 'archivo'; };
const idAdjunto = (n) => crypto.randomBytes(16).toString('hex') + (extDe(n) ? '.' + extDe(n) : '');
const idAdjuntoOk = (id) => /^[A-Za-z0-9._-]{1,80}$/.test(id) && !id.startsWith('.');
const nombreSalaOk = (n) => typeof n === 'string' && [...n.trim()].length >= 1 && [...n.trim()].length <= 60 && !/[\u0000-\u001f]/.test(n);
// PNG de colores (para tener una imagen adjunta de ejemplo sin archivos en el repo).
function pngFalso(w, h, f) {
  const crcT = Array.from({ length: 256 }, (_, n) => { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; return c >>> 0; });
  const crc = (b) => { let c = 0xffffffff; for (const x of b) c = crcT[(c ^ x) & 255] ^ (c >>> 8); return (c ^ 0xffffffff) >>> 0; };
  const trozo = (tipo, datos) => { const l = Buffer.alloc(4); l.writeUInt32BE(datos.length); const td = Buffer.concat([Buffer.from(tipo), datos]); const c = Buffer.alloc(4); c.writeUInt32BE(crc(td)); return Buffer.concat([l, td, c]); };
  const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(w, 0); ihdr.writeUInt32BE(h, 4); ihdr[8] = 8; ihdr[9] = 2;
  const filas = Buffer.alloc((w * 3 + 1) * h);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) { const [r, g, b] = f(x / w, y / h); filas.set([r, g, b], y * (w * 3 + 1) + 1 + x * 3); }
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), trozo('IHDR', ihdr), trozo('IDAT', require('zlib').deflateSync(filas)), trozo('IEND', Buffer.alloc(0))]);
}
function suscribirSala(req, res, s) {
  res.write(`event: estado\ndata: ${JSON.stringify(estadoSala(s))}\n\n`);
  if (!CH.subs.has(s.id)) CH.subs.set(s.id, new Set());
  CH.subs.get(s.id).add(res);
  req.on('close', () => { const c = CH.subs.get(s.id); if (c) c.delete(res); });
}
const salaDe = (id) => CH.salas.find((s) => s.id === Number(id));
const agentesSala = (s) => s.agentes.map((x) => ({ ...x, a: AG.lista.find((a) => a.id === x.id) })).filter((x) => x.a);
function vistaMensaje(m) {
  return { id: m.id, sala: m.sala, momento: m.momento, de: { ...m.de }, para: [...m.para], texto: m.texto, tipo: m.tipo, proceso: m.proceso ? [...m.proceso] : null,
    coste_usd: m.coste_usd, duracion_ms: m.duracion_ms, importado: m.importado, ...(m.tipo === 'aprobacion' ? { aprobacion: APR.deMensaje(m.id) } : {}), adjuntos: m.adjuntos.map((id) => CH.adj.get(id)).filter(Boolean).map((x) => ({ id: x.id, nombre: x.nombre, tipo: x.tipo, tam: x.tam })) };
}
function estadoSala(s) {
  return { id: s.id, nombre: s.nombre, pausada: s.pausada, seguidos: s.seguidos, max_seguidos: s.max_seguidos,
    contexto_sala: { todos: '', agentes: {}, ...(s.contexto || {}) }, contextos: CONTEXTOS,
    agentes: agentesSala(s).map(({ a }) => {
      const p = CH.pensando.get(a.id), aqui = p && p.sala === s.id, pausa = pausaDe(a);
      return { id: a.id, nombre: a.nombre, tipo: a.tipo, estado: aqui ? 'pensando' : (p || a.respondiendo) ? 'ocupado' : 'libre', detalle: aqui ? p.detalle : null,
        cola: CH.pend.has(s.id + ':' + a.id), uso: usoDe(a), pausa: pausa ? { motivo: pausa[0], reanuda: pausa[1] } : null, consumo: a.consumo || null, topes: a.topes, eleccion: { ...(a.eleccion || { modelo: '', esfuerzo: '' }) }, icono: a.icono || null, opciones: opcionesDe(a.tipo), contexto: contextoPara(s, a) };
    }) };
}
function emitir(sala, ev, datos) {
  for (const r of CH.subs.get(sala) || []) r.write(`event: ${ev}\ndata: ${JSON.stringify(datos)}\n\n`);
}
const emitirEstado = (s) => emitir(s.id, 'estado', estadoSala(s));
function publicar(s, n, adjuntos = []) {
  const m = { id: CH.msig++, sala: s.id, momento: n.momento || Date.now(), de: n.de, para: n.para || [], texto: n.texto, tipo: n.tipo || 'mensaje', proceso: n.proceso || null,
    coste_usd: n.coste_usd ?? null, duracion_ms: n.duracion_ms ?? null, importado: !!n.importado, adjuntos: adjuntos.filter((id) => CH.adj.has(id)) };
  for (const id of m.adjuntos) { const x = CH.adj.get(id); if (!x.mensaje) { x.mensaje = m.id; x.sala = s.id; } }
  CH.msgs.push(m);
  if (n.alCrear) n.alCrear(m);
  if (!n.callado) {
    const v = vistaMensaje(m), tipo = m.tipo === 'aprobacion' ? 'aprobacion' : m.de.tipo !== 'agente' ? '' : m.tipo === 'error' ? 'error' : m.tipo === 'mensaje' ? 'respuesta' : '';
    emitir(s.id, 'mensaje', v);
    if (tipo) ACC.emitirAviso({ tipo, sala: s.id, sala_nombre: s.nombre, agente: m.de.nombre, agente_id: m.de.id, texto: String(m.texto || '').slice(0, 200), mensaje: m.id, aprobacion: v.aprobacion || null });
  }
  return m;
}
const sistemaSala = (s, texto) => publicar(s, { de: { tipo: 'sistema', id: null, nombre: 'Crewdeck' }, texto, tipo: 'sistema' });
function mencionados(texto, agentes, excepto) {
  const t = String(texto).toLowerCase(), v = [];
  const hay = (n) => { let i = t.indexOf('@' + n); while (i >= 0) { const c = t[i + 1 + n.length]; if (c === undefined || !/[\p{L}\p{N}]/u.test(c)) return true; i = t.indexOf('@' + n, i + 1); } return false; };
  for (const { a } of agentes) {
    if (a.id === excepto) continue;
    const n = a.nombre.toLowerCase();
    if (hay(n) || hay(n.replace(/\s+/g, ''))) v.push(a.id);
  }
  return v;
}
const espera = (ms) => new Promise((ok) => setTimeout(ok, ms));
function despertar(s, agente) {
  CH.pend.add(s.id + ':' + agente);
  emitirEstado(s);
  if (!CH.corriendo.has(agente)) bucle(agente);
}
async function bucle(agente) {
  CH.corriendo.add(agente);
  try {
    for (;;) {
      const k = [...CH.pend].find((x) => Number(x.split(':')[1]) === agente);
      if (!k) break;
      CH.pend.delete(k);
      await turno(salaDe(k.split(':')[0]), agente);
    }
  } finally { CH.corriendo.delete(agente); }
}
async function turno(s, agente) {
  if (!s) return;
  const x = agentesSala(s).find((y) => y.id === agente);
  if (!x || s.pausada) { emitirEstado(s); return; }
  const a = x.a;
  const nuevos = CH.msgs.filter((m) => m.sala === s.id && m.id > x.visto && !(m.de.tipo === 'agente' && m.de.id === a.id));
  if (!nuevos.length) { emitirEstado(s); return; }
  const pausa = pausaDe(a);
  if (pausa && a.topes.al_tope === 'pausar') {
    const f = new Date(pausa[1] * 1000);
    sistemaSala(s, `${a.nombre} no responde: ${pausa[0]}. Vuelve a estar disponible a las ${String(f.getHours()).padStart(2, '0')}:${String(f.getMinutes()).padStart(2, '0')} del ${String(f.getDate()).padStart(2, '0')}/${String(f.getMonth() + 1).padStart(2, '0')}.`);
    emitirEstado(s); return;
  }
  if (a.estado !== 'funcionando') { sistemaSala(s, `${a.nombre} está apagado. Enciéndelo en Agentes y vuelve a escribirle.`); emitirEstado(s); return; }
  if (a.tipo !== 'eco' && !a.local && !a.token) { sistemaSala(s, `${a.nombre} no tiene su cuenta vinculada.`); emitirEstado(s); return; }
  const ultimo = CH.msgs.filter((m) => m.sala === s.id).pop().id;
  const texto = `Sala «${s.nombre}». Eres ${a.nombre}. Mensajes nuevos:\n\n` + nuevos.map((m) => `[${m.de.nombre}${m.para.includes(a.id) ? ' → ti' : ''}]: ${m.texto}`).join('\n');
  const paso = (p) => { CH.pensando.set(a.id, { sala: s.id, detalle: p }); emitir(s.id, 'proceso', { agente: a.id, paso: p }); emitirEstado(s); };
  const t0 = Date.now();
  CH.pensando.set(a.id, { sala: s.id, detalle: 'Leyendo la sala' }); emitirEstado(s);
  let r;
  if (a.tipo === 'eco') {
    const ult = nuevos[nuevos.length - 1].texto;
    if (/^!ssh /.test(ult)) {
      paso('Eco: pedir comandos SSH');
      const t = await APR.pedirSsh(a, s, ult.slice(5));
      r = { texto: t, pasos: ['Eco: pedir comandos SSH'], coste_usd: 0, error: false };
    } else if (/^!tareas/.test(ult)) {
      // Lista de tareas del agente (ene-2027): tres actualizaciones, despacio para poder capturarla.
      const l = ['Leer la ficha del proyecto', 'Revisar los registros del servidor', 'Arreglar la configuración', 'Probar que arranca'];
      const lista = (n) => l.map((t, i) => ({ texto: i === n ? t.replace(/^(\w+)r /, '$1ndo ').replace('Leendo', 'Leyendo').replace('Probando', 'Probando') : t, estado: i < n ? 'hecha' : i === n ? 'haciendo' : 'pendiente' }));
      for (let n = 0; n < 3; n++) {
        emitir(s.id, 'proceso', { agente: a.id, tareas: lista(n) });
        paso(['Read: memoria/proyectos/web.md', 'Bash: journalctl -u web -n 50', 'Edit: /etc/web/config.toml'][n]);
        await espera(Number(process.env.ECO_TAREAS_MS || 1500));
      }
      r = { texto: 'Eco: listo con las tareas', pasos: ['Lista de tareas: 2 de 4 hechas'], coste_usd: 0, error: false };
    } else {
      await espera(500);
      paso('Eco: repetir el mensaje');
      await espera(700);
      r = { texto: 'Eco: ' + texto, pasos: ['Eco: repetir el mensaje'], coste_usd: 0, error: false };
    }
  } else {
    const pasos = ['Read: Leer memoria/pendientes.md', 'Bash: Ver memoria libre', 'Grep: Buscar «sala» en el proyecto'];
    for (const p of pasos) { await espera(900); paso(p); }
    await espera(900);
    const pide = nuevos[nuevos.length - 1].texto;
    r = /error/i.test(pide) ? { texto: 'Invalid API key · Please run /login', pasos, coste_usd: 0, error: true }
      : { texto: `Respuesta inventada por la API falsa a «${pide.slice(0, 80)}».\n\n- Revisé la **memoria**.\n- La memoria libre está bien.\n\n\`\`\`sh\nfree -h\n\`\`\``, pasos, coste_usd: 0.0123, error: false };
  }
  CH.pensando.delete(a.id);
  if (!s.agentes.includes(x.ref) || !CH.salas.includes(s)) return;
  x.ref.visto = Math.max(x.ref.visto, ultimo);
  a.preguntas++; a.coste_usd += r.coste_usd; a.ultima_respuesta = ahora(); a.turnos.push({ t: ahora(), usd: r.coste_usd, error: r.error });
  const siguientes = r.error ? [] : mencionados(r.texto, agentesSala(s), a.id);
  const m = publicar(s, { de: { tipo: 'agente', id: a.id, nombre: a.nombre }, para: siguientes, texto: r.texto, tipo: r.error ? 'error' : 'mensaje', proceso: r.pasos, coste_usd: r.coste_usd, duracion_ms: Date.now() - t0 });
  x.ref.visto = Math.max(x.ref.visto, m.id);
  if (siguientes.length && !s.pausada) {
    s.seguidos++;
    if (s.seguidos >= s.max_seguidos) { s.pausada = true; sistemaSala(s, `Sala en pausa: ${s.seguidos} turnos seguidos entre agentes. Escribe o pulsa Reanudar para seguir.`); }
    else for (const id of siguientes) despertar(s, id);
  }
  emitirEstado(s);
}
function nuevaSala(nombre, ids) {
  const s = { id: CH.sig++, nombre, agentes: [], pausada: false, seguidos: 0, max_seguidos: 6 };
  ponerAgentes(s, ids);
  CH.salas.push(s);
  return s;
}
function ponerAgentes(s, ids) {
  const viejos = new Map(s.agentes.map((x) => [x.id, x]));
  const fin = CH.msgs.filter((m) => m.sala === s.id).reduce((x, m) => Math.max(x, m.id), 0);
  s.agentes = [...new Set(ids)].map((id) => viejos.get(id) || { id, visto: fin });
  for (const x of s.agentes) x.ref = x;
}
function exportarSala(s) {
  const f = (ms) => { const d = new Date(ms), p = (n) => String(n).padStart(2, '0'); return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`; };
  const v = CH.msgs.filter((m) => m.sala === s.id);
  let t = `# ${s.nombre}\n\nExportado de Crewdeck · ${v.length} mensajes\n\n`;
  for (const m of v) {
    t += `## ${m.de.nombre} · ${f(m.momento)}\n\n${m.texto}\n`;
    if (m.proceso && m.proceso.length) t += '\n<details><summary>Proceso</summary>\n\n' + m.proceso.map((p) => `- ${typeof p === 'string' ? p : (p.tipo === 'texto' ? `*${p.texto}*` : `${p.nombre}: ${p.texto}`)}\n`).join('') + '\n</details>\n';
    for (const id of m.adjuntos) { const x = CH.adj.get(id); if (x) t += `\n- Adjunto: [${x.nombre}](/api/adjuntos/${x.id})\n`; }
    t += '\n';
  }
  return t;
}
if (opcion('listo')) {
  const [eco, cla] = AG.lista;
  const s = nuevaSala('Casa', [eco.id, cla.id]);
  const ayer = Date.now() - 86400000 - 5 * 3600000;
  const frases = ['¿Cómo va la VM?', 'Bien, ya arrancó.', 'Revisa los respaldos cuando puedas.', 'Listo, todo en orden.', 'Gracias.'];
  for (let i = 0; i < 110; i++) {
    const deAg = i % 2 === 1;
    publicar(s, { momento: ayer - (110 - i) * 600000, de: deAg ? { tipo: 'agente', id: eco.id, nombre: eco.nombre } : { tipo: 'usuario', id: 1, nombre: 'admin' }, para: deAg ? [] : [eco.id],
      texto: `${deAg ? 'Eco: ' : ''}${frases[i % frases.length]} (mensaje ${i + 1})`, proceso: deAg ? ['Eco: repetir el mensaje'] : null, coste_usd: deAg ? 0 : null, duracion_ms: deAg ? 840 : null, callado: true });
  }
  const img = { id: idAdjunto('atardecer.png'), nombre: 'atardecer.png', tipo: 'image/png', datos: pngFalso(320, 200, (x, y) => [200 + 55 * x | 0, 110 + 60 * y | 0, 80 + 60 * (1 - y) | 0]) };
  const doc = { id: idAdjunto('notas de la VM.pdf'), nombre: 'notas de la VM.pdf', tipo: 'application/pdf', datos: Buffer.from('%PDF-1.4\n% PDF de adorno\n') };
  const pieza = { id: idAdjunto('soporte.glb'), nombre: 'soporte.glb', tipo: 'model/gltf-binary', datos: Buffer.alloc(2048) };
  for (const x of [img, doc, pieza]) { x.tam = x.datos.length; CH.adj.set(x.id, x); }
  const hoy = Date.now() - 40 * 60000;
  publicar(s, { momento: hoy, de: { tipo: 'usuario', id: 1, nombre: 'admin' }, para: [cla.id], texto: '@Claude A revisa la **memoria libre** del servidor y dime si hace falta algo.\n\nTe dejo la foto del rack y las notas.', callado: true }, [img.id, doc.id]);
  publicar(s, { momento: hoy + 95000, de: { tipo: 'agente', id: cla.id, nombre: cla.nombre }, para: [], texto: 'Revisé el servidor:\n\n| Recurso | Uso |\n|---|---|\n| Memoria | 3,1 / 8 GB |\n| Disco | 41 % |\n\nTodo bien. Si quieres, *mañana* reviso los respaldos.\n\n```sh\nfree -h\n```',
    proceso: [
      { tipo: 'herramienta', nombre: 'Read', texto: '/memoria/equipos.md', archivo: '/memoria/equipos.md', ts: hoy + 78000 },
      { tipo: 'herramienta', nombre: 'Grep', texto: 'memoria', patron: 'memoria', ts: hoy + 79000 },
      { tipo: 'texto', texto: 'Ahora miro la memoria y el disco del servidor.', ts: hoy + 81000 },
      { tipo: 'herramienta', nombre: 'Bash', texto: 'Ver memoria libre', cmd: 'free -h', ts: hoy + 82000 },
      { tipo: 'herramienta', nombre: 'Bash', texto: '', cmd: 'df -h / | tail -1', ts: hoy + 86000 },
      { tipo: 'herramienta', nombre: 'Edit', texto: '/memoria/notas.md', archivo: '/memoria/notas.md', ts: hoy + 90000 },
    ], coste_usd: 0.0342, duracion_ms: 18400, callado: true });
  publicar(s, { momento: hoy + 300000, de: { tipo: 'sistema', id: null, nombre: 'Crewdeck' }, texto: 'Sala reanudada.', tipo: 'sistema', callado: true });
  publicar(s, { momento: hoy + 360000, de: { tipo: 'usuario', id: 1, nombre: 'admin' }, para: [eco.id], texto: 'Aquí va la pieza para imprimir.', callado: true }, [pieza.id]);
  publicar(s, { momento: hoy + 362000, de: { tipo: 'agente', id: eco.id, nombre: eco.nombre }, para: [], texto: 'Eco: Aquí va la pieza para imprimir.', proceso: ['Eco: repetir el mensaje'], coste_usd: 0, duracion_ms: 1200, callado: true });
  for (const x of s.agentes) x.visto = CH.msig - 1;
  const p = nuevaSala('Pruebas del eco', [eco.id]);
  publicar(p, { momento: Date.now() - 3 * 86400000, de: { tipo: 'usuario', id: 1, nombre: 'admin' }, para: [eco.id], texto: 'Hola', callado: true });
  publicar(p, { momento: Date.now() - 3 * 86400000 + 1500, de: { tipo: 'agente', id: eco.id, nombre: eco.nombre }, para: [], texto: 'Eco: Hola', proceso: ['Eco: repetir el mensaje'], coste_usd: 0, duracion_ms: 900, callado: true });
  for (const x of p.agentes) x.visto = CH.msig - 1;
  if (opcion('usuarios')) p.miembros = [E.usuarios.get('lucia').id]; // lucia (miembro) solo ve «Pruebas del eco»
}

// ---- Datos del sistema (inventados, con algo de movimiento) ----
const inicio = Date.now() - (3 * 86400 + 5 * 3600) * 1000;
let uso = 22;
const GB = 1024 ** 3;
// Crewdeck Lite: lo mismo que nucleo/src/plataforma.rs en modo android.
const LITE = {
  estado: { plataforma: 'android', capacidades: { docker: false, discos: false, raid: false, cortafuegos: false, red: false, vpn: false, smb: false, vms: false, energia: false, sedes: false, tunel: false, agentes: false, apps_android: true } },
  sin: ['/api/docker', '/api/tienda', '/api/smb', '/api/vms', '/api/vpn', '/api/sedes', '/api/tunel', '/api/sistema/cortafuegos', '/api/sistema/discos', '/api/sistema/raid', '/api/sistema/red', '/api/monitoreo/smart', '/api/monitoreo/ups'],
  falta(m, ruta) {
    const bajo = (p) => ruta === p || ruta.startsWith(p + '/');
    return LITE.sin.some(bajo) || (bajo('/api/agentes') && m !== 'GET');
  },
  sistema: () => ({
    equipo: E.nombre_equipo, so: 'Alpine Linux v3.22', kernel: '6.1.75-android14', cpu: { modelo: '', nucleos: 0, uso: null },
    ram: { total: 8 * GB, usada: 4.6 * GB }, temperatura: 34,
    // Como un teléfono de verdad: el mismo espacio en varios montajes y muchos del sistema sin datos.
    discos: [{ nombre: 'block/dm-25', tamano: 128 * 1e9, usado: 71 * 1e9, montaje: '/', sistema_archivos: 'erofs', tipo: 'desconocido' },
      { nombre: 'binder', tamano: 0, usado: 0, montaje: '/dev/binderfs', sistema_archivos: 'binder', tipo: 'desconocido' },
      { nombre: 'adb', montaje: '/dev/usb-ffs/adb', sistema_archivos: 'functionfs', tipo: 'desconocido' },
      { nombre: 'block/sdc19', montaje: '/mnt/vendor/protect_f', sistema_archivos: 'ext4', tipo: 'desconocido' },
      { nombre: 'block/dm-40', tamano: 128 * 1e9, usado: 71 * 1e9, montaje: '/data', sistema_archivos: 'f2fs', tipo: 'desconocido' },
      { nombre: 'block/sda5', tamano: 4 * 1e9, usado: 3.1 * 1e9, montaje: '/vendor', sistema_archivos: 'erofs', tipo: 'desconocido' }],
    red: [], tiempo_encendido: Math.round((Date.now() - inicio) / 1000),
  }),
};
function sistema() {
  if (opcion('telefono')) return LITE.sistema();
  uso = Math.max(3, Math.min(97, uso + (Math.random() - 0.5) * 14));
  return {
    equipo: E.nombre_equipo,
    so: 'Ubuntu 24.04.1 LTS',
    kernel: '6.8.0-49-generic',
    cpu: { modelo: 'Intel(R) Core(TM) i5-8500T CPU @ 2.10GHz', nucleos: 6, uso: Math.round(uso * 10) / 10 },
    ram: { total: 16 * GB, usada: Math.round((5.2 + Math.random() * 0.6) * GB) },
    temperatura: Math.round(44 + Math.random() * 6),
    discos: [
      { nombre: 'nvme0n1', modelo: 'Samsung SSD 970 EVO 500GB', tamano: 500 * 1e9, usado: 190 * 1e9, montaje: '/', sistema_archivos: 'ext4', tipo: 'ssd' },
      { nombre: 'sda', modelo: 'WDC WD40EFRX', tamano: 4000 * 1e9, usado: 3500 * 1e9, montaje: '/mnt/datos', sistema_archivos: 'ext4', tipo: 'hdd' },
      { nombre: 'sdb', modelo: 'Seagate ST2000DM008', tamano: 2000 * 1e9, usado: 1930 * 1e9, montaje: '/mnt/respaldo', sistema_archivos: 'btrfs', tipo: 'hdd' },
      { nombre: 'sdc', modelo: 'Kingston DataTraveler', tamano: 32 * 1e9, usado: null, montaje: null, sistema_archivos: null, tipo: 'desconocido' },
      { nombre: 'vda', modelo: 'QEMU HARDDISK', tamano: 20 * 1e9, usado: 6.4 * 1e9, montaje: '/var/lib/crewdeck', sistema_archivos: 'ext4', tipo: 'virtual' },
    ],
    red: [
      { interfaz: 'enp1s0', ipv4: '192.168.0.37', ipv6: 'fe80::1e69:7aff:fe0b:12', tipo: 'cable', velocidad: 1000 },
      { interfaz: 'wlp2s0', ipv4: null, ipv6: null, tipo: 'wifi', velocidad: null },
      { interfaz: 'docker0', ipv4: '172.17.0.1', ipv6: null, tipo: 'puente', velocidad: null },
    ],
    tiempo_encendido: Math.round((Date.now() - inicio) / 1000),
  };
}

// ---- Utilidades HTTP ----
function json(res, codigo, datos, cab = {}) {
  const cuerpo = JSON.stringify(datos);
  res.writeHead(codigo, { 'Content-Type': 'application/json; charset=utf-8', 'Cache-Control': 'no-store', ...cab });
  res.end(cuerpo);
}
const error = (res, codigo, msg, extra = {}) => json(res, codigo, { error: msg, ...extra });
function leerCuerpo(req, max = 64 * 1024) {
  return new Promise((ok, mal) => {
    let t = '';
    req.setEncoding('utf8');
    req.on('data', (c) => { t += c; if (t.length > max) { mal(new Error('demasiado grande')); req.destroy(); } });
    req.on('end', () => { if (!t) return ok({}); try { const d = JSON.parse(t); ok(d && typeof d === 'object' && !Array.isArray(d) ? d : null); } catch (e) { ok(null); } });
    req.on('error', mal);
  });
}
function leerBytes(req, max) {
  return new Promise((ok, mal) => {
    const v = []; let n = 0;
    req.on('data', (c) => { n += c.length; if (n > max) { mal(new Error('demasiado grande')); req.destroy(); } else v.push(c); });
    req.on('end', () => ok(Buffer.concat(v)));
    req.on('error', mal);
  });
}
function cookie(req, nombre) {
  const c = req.headers.cookie || '';
  for (const parte of c.split(';')) {
    const [k, ...v] = parte.trim().split('=');
    if (k === nombre) return decodeURIComponent(v.join('='));
  }
  return null;
}
function sesionDe(req) {
  const t = cookie(req, 'crewdeck_sesion');
  const s = t && E.sesiones.get(t);
  if (!s || s.expira <= ahora()) return null;
  if (s.usada === null || s.usada < ahora() - 60) s.usada = ahora();
  return s;
}
function usuarioDe(req) {
  const s = sesionDe(req);
  return s ? E.usuarios.get(s.usuario) || null : null;
}
// Como el núcleo: el id público de una sesión son los 16 primeros caracteres de la huella del token.
function abrirSesion(usuario, ip, agente, creada = ahora(), usada = null) {
  const t = crypto.randomBytes(24).toString('hex');
  const id = crypto.createHash('sha256').update(t).digest('hex').slice(0, 16);
  E.sesiones.set(t, { id, usuario, creada, expira: creada + DURACION, usada, ip: ip || null, agente: agente || null });
  return `crewdeck_sesion=${t}; Path=/; HttpOnly; SameSite=Strict; Max-Age=${DURACION}`;
}
const ipDe = (req) => String(req.socket.remoteAddress || '').replace(/^::ffff:/, '') || null;
const nuevaSesion = (req, usuario) => abrirSesion(usuario, ipDe(req), req.headers['user-agent']);
function cerrarOtras(usuario, actual) {
  let n = 0;
  for (const [t, s] of E.sesiones) if (s.usuario === usuario && t !== actual) { E.sesiones.delete(t); n++; }
  return n;
}
// QR de adorno (no escaneable): una cuadrícula derivada del secreto, con los tres ojos de un QR.
function qrFalso(secreto) {
  const n = 25, h = crypto.createHash('sha512').update(secreto).digest();
  let r = '';
  const ojo = (x, y) => x < 7 && y < 7 || x >= n - 7 && y < 7 || x < 7 && y >= n - 7;
  for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) {
    let negro;
    if (ojo(x, y)) { const cx = x < 7 ? x : x - (n - 7), cy = y < 7 ? y : y - (n - 7); negro = cx === 0 || cx === 6 || cy === 0 || cy === 6 || (cx >= 2 && cx <= 4 && cy >= 2 && cy <= 4); }
    else negro = (h[(y * n + x) % h.length] >> ((x + y) % 8)) & 1;
    if (negro) r += `<rect x="${x + 4}" y="${y + 4}" width="1" height="1"/>`;
  }
  return `<?xml version="1.0" standalone="yes"?><svg xmlns="http://www.w3.org/2000/svg" version="1.1" width="${(n + 8) * 8}" height="${(n + 8) * 8}" viewBox="0 0 ${n + 8} ${n + 8}" shape-rendering="crispEdges"><rect width="100%" height="100%" fill="#fff"/><g fill="#000">${r}</g></svg>`;
}
function base32(buf) {
  const A = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
  let bits = 0, v = 0, s = '';
  for (const b of buf) { v = (v << 8) | b; bits += 8; while (bits >= 5) { s += A[(v >>> (bits - 5)) & 31]; bits -= 5; } }
  if (bits) s += A[(v << (5 - bits)) & 31];
  return s;
}
// Personalización (encargo 55a): fondo e idioma por usuario; imagen del equipo común. --ingles: el admin empieza en inglés.
const PERSO = { equipo: null, fondos: new Map() };
const firmaImg = (b) => (b[0] === 0xff && b[1] === 0xd8 && b[2] === 0xff ? 'image/jpeg' : b.slice(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])) ? 'image/png' : b.slice(0, 4).toString() === 'RIFF' && b.slice(8, 12).toString() === 'WEBP' ? 'image/webp' : null);
const publico = (u) => ({ id: u.id, usuario: u.usuario, rol: u.rol, tema: u.tema, menu_plegado: u.menu_plegado, totp_activo: u.totp_activo,
  fondo: u.fondo === 'propio' && !PERSO.fondos.has(u.id) ? 'ninguno' : (u.fondo || 'ninguno'), fondo_propio: PERSO.fondos.has(u.id) ? PERSO.fondos.get(u.id).v : null,
  idioma: u.idioma || (opcion('ingles') ? 'en' : 'es'), equipo_imagen: PERSO.equipo ? PERSO.equipo.v : null });

// ---- API ----
const DK = {};
const apiDocker = require('./api-falsa-docker.js')({ json, error, opcion, comp: DK });
const EQ = require('./api-falsa-equipos.js')({ json, error, opcion, nombreEquipo: () => E.nombre_equipo });
const APR = require('./api-falsa-aprobaciones.js')({ json, error, opcion, valor, agentes: () => AG.lista, equipos: EQ.equipos, publicar: (s, n) => publicar(s, n), emitir: (s, ev, d) => emitir(s, ev, d) });
const ACC = require('./api-falsa-accesos.js')({ json, error, opcion, puerto: PUERTO, docker: DK });
const SEG = require('./api-falsa-seguridad.js')({ json, error, opcion, qr: qrFalso });
const TG = require('./api-falsa-telegram.js')({ json, error, opcion, usuarios: () => [...E.usuarios.values()] });
const INSTALADO = global.CREWDECK_INSTALADO = {};
const TU = require('./api-falsa-tunel.js')({ json, error, opcion, puerto: PUERTO, instalado: (q) => { INSTALADO[q] = true; } });
const MON = require('./api-falsa-monitoreo.js')({ json, error, opcion, equipos: EQ.equipos, nombreEquipo: () => E.nombre_equipo });
const AND = require('./api-falsa-android.js')({ json, error, opcion, equipos: EQ.equipos, medidas: MON.medidas, cookie });
const AAP = require('./api-falsa-android-apps.js')({ json, error, opcion, equipos: EQ.equipos });
const VPN = require('./api-falsa-vpn.js')({ json, error, opcion, qr: qrFalso });
const SED = require('./api-falsa-sedes.js')({ json, error, opcion, qr: qrFalso, vpn: VPN.estado });
const RSP = require('./api-falsa-respaldos.js')({ json, error, opcion, equipos: EQ.equipos, nubes: () => NUB.posibles(), nube: (id) => NUB.nube(id), computadoras: () => SMB.historial() });
const CHA = require('./api-falsa-chat.js')({ json, error, opcion });
const TAR = require('./api-falsa-tareas.js')({ json, error, opcion, equipos: EQ.equipos, salas: () => CH.salas.map(estadoSala) });
const DSP = require('./api-falsa-despliegues.js')({ json, error, opcion, equipos: EQ.equipos, repos: () => REPOS.lista, respaldos: () => RSP.recetas() });
const VMS = require('./api-falsa-vms.js')({ json, error, opcion });
const NT = require('./api-falsa-notas.js')({ json, error, opcion, usuarios: () => [...E.usuarios.values()] });
const TERM = require('./api-falsa-terminal.js')({ json, error, opcion, hash, TOTP_FIJO, usuarioDe, contenedores: () => DK.C || [], equipos: EQ.equipos });
const apiDiscos = require('./api-falsa-discos.js')({ json, error, opcion });
const AR = require('./api-falsa-archivos.js')({ json, error });
const NUB = require('./api-falsa-nubes.js')({ json, error, opcion, fuentes: AR.FUENTES, carpeta: AR.carpeta });
const SMB = require('./api-falsa-smb.js')({ json, error });
const TSC = require('./api-falsa-tailscale.js')({ json, error, opcion });
const SINC = require('./api-falsa-sincronizar.js')({ json, error, opcion, nombreEquipo: () => E.nombre_equipo });
const DISP = require('./api-falsa-dispositivos.js')({ json, error, opcion });
const FJ = require('./api-falsa-forgejo.js')({ json, error, opcion });
const COMP = require('./api-falsa-complementos.js')({ json, error, opcion, nombreEquipo: () => E.nombre_equipo, equipos: () => EQ.equipos() });
const DLN = require('./api-falsa-dlna.js')({ json, error, opcion, carpetas: () => [...CARP.lista].sort((x, y) => x.nombre.localeCompare(y.nombre)) });
const IAL = require('./api-falsa-ia-local.js')({ json, error, opcion, nombreEquipo: () => E.nombre_equipo, equipos: () => EQ.equipos(), agentes: () => AG.lista,
  nuevoAgente: (n, t, x) => { const a = agenteNuevo(n, t, x); AG.lista.push(a); return a; }, vista: (a) => vistaAgente(a), salas: () => CH.salas,
  alSala: (sl, id) => { if (!sl.agentes.some((x) => x.id === id)) sl.agentes.push({ id, visto: CH.msig - 1 }); } });
const BIA = require('./api-falsa-busqueda-ia.js')({ json, error, servidores: () => IAL.servidores() });
const DET = require('./api-falsa-detalles.js')({ json, error, opcion, equipoDe: (id) => MON.equipoDe(id) });
const RED = require('./api-falsa-red.js')({ json, error, opcion, valor });
const apiTienda = require('./api-falsa-tienda.js')({ json, error, opcion, docker: DK });
const apiUsuarios = require('./api-falsa-usuarios.js')({ json, error, E, hash, crearUsuario, ahora, alQuitar: (u) => (AR.apartarPersonal ? AR.apartarPersonal(u) : null) });
const apiRespaldo = require('./api-falsa-respaldo.js')({ json, error, E, CODIGO, hash, nuevaSesionLimpia: () => {},
  vacio: () => !AG.lista.length && !CH.salas.length && !REPOS.lista.length && !CARP.lista.length });

// S2c: «pedir a un agente que lo revise». Publica en la sala, a nombre de quien lo pide, un mensaje
// para el agente con el informe del contenedor como adjunto (claves del registro tapadas).
const taparClaves = (l) => l.replace(/(Bearer\s+)\S+/gi, '$1[tapado]').replace(/((?:password|passwd|pass|token|secret|secreto|clave|api[_-]?key)\s*[=:]\s*)\S+/gi, '$1[tapado]').replace(/(\/\/[^\s:/@]+:)[^\s@/]+@/g, '$1[tapado]@');
async function revisarContenedor(req, res, ruta, m, cuerpo, yo) {
  const r = /^\/api\/docker\/contenedores\/([^/]+)\/revisar$/.exec(ruta);
  if (!r || m !== 'POST') return false;
  if (!yo) return (error(res, 401, 'Inicia sesión.'), true);
  if (yo.rol !== 'administrador') return (error(res, 403, 'Esto solo lo puede hacer un administrador'), true);
  if (opcion('sin-docker')) return (error(res, 503, 'Docker no está instalado o Crewdeck no puede usarlo'), true);
  const id = decodeURIComponent(r[1]);
  const c = (DK.C || []).find((x) => x.id === id || x.id.startsWith(id) || x.nombre === id);
  if (!c) return (error(res, 404, 'Ese contenedor no existe'), true);
  const s = salaDe(cuerpo.sala);
  if (!s) return (error(res, 404, 'Esa sala no existe'), true);
  const ags = agentesSala(s);
  if (!ags.length) return (error(res, 400, 'Esa sala no tiene agentes'), true);
  const ag = cuerpo.agente == null || cuerpo.agente === '' ? ags[0] : ags.find((x) => x.id === cuerpo.agente);
  if (!ag) return (error(res, 400, 'Ese agente no está en la sala'), true);
  const n = Math.min(2000, Math.max(1, Number(cuerpo.lineas) || 300));
  const lineas = (DK.registrosDe ? DK.registrosDe(c) : []).slice(-n).map(taparClaves);
  const informe = [`Contenedor: ${c.nombre} (${c.id})`, `Imagen: ${c.imagen}`, `Estado: ${c.estado}`, `Código de salida: ${c.codigo_salida}`, `Reinicios: ${c.reinicios}`, `Salud: ${c.salud || '—'}`,
    `Puertos: ${(c.puertos || []).map((p) => (p.publico ? `${p.publico}->${p.interno}` : p.interno)).join(', ') || '—'}`,
    `Montajes: ${(c.montajes || []).map((x) => `${x.nombre || x.origen} -> ${x.destino}`).join(', ') || '—'}`,
    `Variables (solo nombres): ${(c.variables || []).join(', ') || '—'}`, '', `Últimas ${lineas.length} líneas del registro:`, ...lineas].join('\n');
  const nom = `revision-${c.nombre}.txt`;
  const x = { id: idAdjunto(nom), nombre: nom, tipo: 'text/plain', datos: Buffer.from(informe) };
  x.tam = x.datos.length; CH.adj.set(x.id, x);
  const nota = typeof cuerpo.nota === 'string' ? cuerpo.nota.trim().slice(0, 4000) : '';
  const texto = `@${ag.a.nombre} ¿Puedes revisar el contenedor **${c.nombre}**? Está ${c.estado === 'restarting' ? 'reiniciándose' : c.estado === 'running' ? 'encendido' : 'detenido'}${c.codigo_salida ? ` (código ${c.codigo_salida})` : ''}. Te adjunto su estado y sus últimos registros.${nota ? `\n\n${nota}` : ''}`;
  s.seguidos = 0; s.pausada = false;
  const msj = publicar(s, { de: { tipo: 'usuario', id: yo.id, nombre: yo.usuario }, para: [ag.id], texto }, [x.id]);
  despertar(s, ag.id);
  emitirEstado(s);
  return (json(res, 200, { sala: s.id, agente: ag.id, mensaje: vistaMensaje(msj) }), true);
}

async function api(req, res, ruta) {
  const m = req.method;
  let cuerpo = {};
  if (m === 'POST' || m === 'PATCH' || m === 'PUT' || m === 'DELETE') {
    const bytes = (m === 'POST' || m === 'PUT') && (ruta === '/api/adjuntos' || ruta.startsWith('/api/adjuntos/') || ruta === '/api/respaldo/subir' || ruta === '/api/vms/iso' || ruta === '/api/archivos/subir' || ruta === '/api/yo/fondo' || ruta === '/api/personalizacion/equipo');
    try { cuerpo = bytes ? await leerBytes(req, 200 * 1024 * 1024) : await leerCuerpo(req, ruta === '/api/salas/importar' ? 100 * 1024 * 1024 : ruta.startsWith('/api/notas') ? 512 * 1024 : 64 * 1024); } catch (e) { return error(res, 413, 'La petición es demasiado grande.'); }
    if (cuerpo === null) return error(res, 400, 'El cuerpo debe ser un objeto JSON.');
  }
  const ruta_m = `${m} ${ruta}`;

  if (ruta_m === 'GET /api/salud') return json(res, 200, { ok: true, version: VERSION });
  if (ruta_m === 'GET /api/estado') return json(res, 200, { version: VERSION, primer_arranque: E.primer_arranque, nombre_equipo: E.nombre_equipo, idioma: E.idioma, ...(opcion('telefono') ? LITE.estado : {}) });
  if (opcion('telefono') && LITE.falta(m, ruta)) return json(res, 501, { error: 'Esto no está disponible cuando el servidor es un teléfono', motivo: 'android' });

  if (ruta_m === 'POST /api/primer-arranque') {
    if (!E.primer_arranque) return error(res, 409, 'Crewdeck ya está configurado.');
    const { codigo, usuario, contrasena, idioma, modo } = cuerpo;
    if (typeof codigo !== 'string' || codigo.trim().toUpperCase() !== CODIGO) return error(res, 403, 'El código de primer arranque no coincide.');
    if (typeof usuario !== 'string' || !USUARIO_OK.test(usuario)) return error(res, 400, 'El usuario debe tener de 3 a 32 caracteres: letras, números, punto, guion o guion bajo');
    if (typeof contrasena !== 'string' || [...contrasena].length < 10) return error(res, 400, 'La contraseña debe tener al menos 10 caracteres');
    if (!['agentes', 'servidor', 'ambos'].includes(modo)) return error(res, 400, 'Modo no válido.');
    if (typeof idioma === 'string' && idioma) E.idioma = idioma;
    E.modo = modo;
    crearUsuario(usuario, contrasena, { totp_activo: opcion('totp') });
    E.primer_arranque = false;
    console.log(`[primer arranque] cuenta «${usuario}» creada · modo ${modo} · idioma ${E.idioma}`);
    return json(res, 200, publico(E.usuarios.get(usuario)), { 'Set-Cookie': nuevaSesion(req, usuario) });
  }

  if (ruta_m === 'POST /api/sesion') {
    if (E.primer_arranque) return error(res, 409, 'Primero termina el primer arranque.');
    const { usuario, contrasena, totp } = cuerpo;
    const u = typeof usuario === 'string' && E.usuarios.get(usuario.trim());
    if (!u || typeof contrasena !== 'string' || hash(contrasena, u.sal) !== u.hash) return error(res, 401, 'Usuario o contraseña incorrectos.');
    if (u.totp_activo) {
      if (totp === undefined || totp === null || totp === '') return error(res, 401, 'Escribe el código de tu aplicación de autenticación', { falta_totp: true });
      if (String(totp).replace(/\s/g, '') !== TOTP_FIJO) return error(res, 401, 'El código no es válido o ya se usó. Espera al siguiente.', { falta_totp: true });
    }
    return json(res, 200, publico(u), { 'Set-Cookie': nuevaSesion(req, u.usuario) });
  }

  if (ruta_m === 'DELETE /api/sesion') {
    const t = cookie(req, 'crewdeck_sesion');
    if (t) E.sesiones.delete(t);
    return json(res, 200, { ok: true }, { 'Set-Cookie': 'crewdeck_sesion=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0' });
  }

  const yo = usuarioDe(req);
  if (await CHA.apiChat(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash, (id) => APR.buscar(id))) return;
  if (await apiRespaldo(req, res, ruta, m, cuerpo, yo)) return;
  if (await RED.apiRed(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (await RED.apiCortafuegos(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (!yo && (ruta === '/api/yo' || ruta.startsWith('/api/yo/') || ruta === '/api/sistema' || ruta === '/api/agentes' || ruta.startsWith('/api/agentes/') || ruta === '/api/reglas' || ruta.startsWith('/api/carpetas') || ruta.startsWith('/api/memoria') || ruta.startsWith('/api/repos') || ruta.startsWith('/api/salas') || ruta.startsWith('/api/usuarios') || ruta.startsWith('/api/adjuntos'))) return error(res, 401, 'Inicia sesión.');
  if (opcion('telefono') && ruta_m === 'GET /api/agentes') return json(res, 200, []);
  const token = cookie(req, 'crewdeck_sesion');
  const exigir = (c) => typeof c === 'string' && hash(c, yo.sal) === yo.hash;

  if (ruta_m === 'GET /api/yo') return json(res, 200, { ...publico(yo), seguridad: SEG.yo(yo) });
  if (yo && apiUsuarios(req, res, ruta, m, cuerpo, yo)) return;
  if (ruta_m === 'PATCH /api/yo') {
    if ('tema' in cuerpo && !TEMAS.includes(cuerpo.tema)) return error(res, 400, 'Tema no válido.');
    if ('menu_plegado' in cuerpo && typeof cuerpo.menu_plegado !== 'boolean') return error(res, 400, 'menu_plegado debe ser verdadero o falso.');
    if ('fondo' in cuerpo && !['ninguno', 'aurora', 'dunas', 'malla', 'propio'].includes(cuerpo.fondo)) return error(res, 400, 'Fondo no válido');
    if (cuerpo.fondo === 'propio' && !PERSO.fondos.has(yo.id)) return error(res, 400, 'Primero sube tu imagen');
    if ('idioma' in cuerpo && !['es', 'en'].includes(cuerpo.idioma)) return error(res, 400, 'Idioma no válido');
    if ('fondo' in cuerpo) yo.fondo = cuerpo.fondo;
    if ('idioma' in cuerpo) yo.idioma = cuerpo.idioma;
    if ('tema' in cuerpo) yo.tema = cuerpo.tema;
    if ('menu_plegado' in cuerpo) yo.menu_plegado = cuerpo.menu_plegado;
    return json(res, 200, publico(yo));
  }
  if (ruta === '/api/yo/fondo' || ruta === '/api/personalizacion/equipo') {
    const eq = ruta === '/api/personalizacion/equipo';
    if (eq && m !== 'GET' && yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto');
    const actual = eq ? PERSO.equipo : PERSO.fondos.get(yo.id);
    if (m === 'GET') { if (!actual) return error(res, 404, 'No hay imagen'); res.writeHead(200, { 'Content-Type': actual.tipo, 'X-Content-Type-Options': 'nosniff' }); return res.end(actual.b); }
    if (m === 'PUT') {
      const b = Buffer.isBuffer(cuerpo) ? cuerpo : Buffer.alloc(0), tipo = firmaImg(b), max = eq ? 2 : 4;
      if (!b.length) return error(res, 400, 'No llegó ninguna imagen');
      if (b.length > max * 1024 * 1024) return error(res, 400, `La imagen pasa de ${max} MB: elige una más pequeña`);
      if (!tipo) return error(res, 400, 'Solo se admiten imágenes JPEG, PNG o WebP');
      const x = { b, tipo, v: Date.now() };
      if (eq) PERSO.equipo = x; else { PERSO.fondos.set(yo.id, x); yo.fondo = 'propio'; }
      return json(res, 200, publico(yo));
    }
    if (m === 'DELETE') { if (eq) PERSO.equipo = null; else { PERSO.fondos.delete(yo.id); if (yo.fondo === 'propio') yo.fondo = 'ninguno'; } return json(res, 200, publico(yo)); }
  }
  if (ruta_m === 'GET /api/sistema') return json(res, 200, sistema());

  // ---- Hito 2: cuenta y seguridad ----
  if (ruta_m === 'POST /api/yo/contrasena') {
    const { actual, nueva } = cuerpo;
    if (!exigir(actual)) return error(res, 403, 'La contraseña actual no es correcta');
    if (typeof nueva !== 'string' || [...nueva].length < 10) return error(res, 400, 'La contraseña debe tener al menos 10 caracteres');
    if (nueva === actual) return error(res, 400, 'La nueva contraseña debe ser distinta de la actual');
    yo.sal = crypto.randomBytes(8).toString('hex');
    yo.hash = hash(nueva, yo.sal);
    return json(res, 200, { ok: true, sesiones_cerradas: cerrarOtras(yo.usuario, token) });
  }
  if (ruta_m === 'POST /api/yo/totp/preparar') {
    if (yo.totp_activo) return error(res, 409, 'La verificación en dos pasos ya está activa');
    if (!exigir(cuerpo.contrasena)) return error(res, 403, 'La contraseña actual no es correcta');
    yo.totp_pendiente = base32(crypto.randomBytes(20));
    const uri = `otpauth://totp/${encodeURIComponent('Crewdeck (' + E.nombre_equipo + ')')}:${encodeURIComponent(yo.usuario)}?secret=${yo.totp_pendiente}&issuer=Crewdeck&algorithm=SHA1&digits=6&period=30`;
    return json(res, 200, { secreto: yo.totp_pendiente, uri, qr_svg: qrFalso(yo.totp_pendiente) });
  }
  if (ruta_m === 'POST /api/yo/totp/activar') {
    if (!yo.totp_pendiente) return error(res, 409, 'Primero genera el código QR');
    if (String(cuerpo.codigo || '').replace(/\s/g, '') !== TOTP_FIJO) return error(res, 400, 'El código no coincide. Revisa que la hora del móvil sea correcta.');
    yo.totp_pendiente = null;
    yo.totp_activo = true;
    return json(res, 200, publico(yo));
  }
  if (ruta_m === 'DELETE /api/yo/totp') {
    if (!exigir(cuerpo.contrasena)) return error(res, 403, 'La contraseña actual no es correcta');
    if (!yo.totp_activo || String(cuerpo.codigo || '').replace(/\s/g, '') !== TOTP_FIJO) return error(res, 403, 'El código no es válido');
    yo.totp_activo = false;
    return json(res, 200, publico(yo));
  }
  if (ruta_m === 'GET /api/yo/sesiones') {
    const lista = [...E.sesiones].filter(([, s]) => s.usuario === yo.usuario && s.expira > ahora())
      .map(([t, s]) => ({ id: s.id, creada: s.creada, expira: s.expira, usada: s.usada, ip: s.ip, agente: s.agente, actual: t === token }))
      .sort((a, b) => (b.usada || b.creada) - (a.usada || a.creada));
    return json(res, 200, lista);
  }
  if (ruta_m === 'DELETE /api/yo/sesiones') return json(res, 200, { ok: true, cerradas: cerrarOtras(yo.usuario, token) });
  const una = /^\/api\/yo\/sesiones\/([^/]+)$/.exec(ruta);
  if (una && m === 'DELETE') {
    for (const [t, s] of E.sesiones) if (s.usuario === yo.usuario && s.id === una[1]) { E.sesiones.delete(t); return json(res, 200, { ok: true }); }
    return error(res, 404, 'Esa sesión ya no existe');
  }

  // ---- Hito 4: agentes ----
  if (/^\/api\/agentes\/\d+\/vms$/.test(ruta) && await VMS.apiVms(req, res, ruta, m, cuerpo, yo)) return;
  // crewdeck-docker (2026-12-24): nivel y permiso de instalar de cada agente.
  const dkAg = /^\/api\/agentes\/(\d+)\/docker$/.exec(ruta);
  if (dkAg) {
    if (yo.rol !== 'administrador') return error(res, 403, 'Esto solo lo puede hacer un administrador');
    const a = AG.lista.find((x) => x.id === Number(dkAg[1]));
    if (!a) return error(res, 404, 'Ese agente no existe');
    if (m === 'PUT') {
      if (!['prohibido', 'ver', 'controlar'].includes(cuerpo && cuerpo.nivel)) return error(res, 400, 'Nivel no válido');
      a.docker = { nivel: cuerpo.nivel, crear: !!cuerpo.crear };
    }
    const d = a.docker || { nivel: 'prohibido', crear: false };
    return json(res, 200, { ...d, niveles: ['prohibido', 'ver', 'controlar'] });
  }
  if (ruta === '/api/agentes' || ruta.startsWith('/api/agentes/')) {
    if (yo.rol !== 'administrador') return error(res, 403, 'Esto solo lo puede hacer un administrador');
    if (ruta_m === 'GET /api/agentes/tipos') return json(res, 200, TIPOS_AGENTE.map((t) => ({ ...t, ...opcionesDe(t.tipo) })));
    if (ruta_m === 'GET /api/agentes') return json(res, 200, AG.lista.map(vistaAgente));
    if (ruta_m === 'POST /api/agentes') {
      const nombre = typeof cuerpo.nombre === 'string' ? cuerpo.nombre.trim() : '';
      if (![...nombre].length || [...nombre].length > 32 || !/^[\p{L}\p{N} ._-]+$/u.test(nombre)) return error(res, 400, 'El nombre debe tener de 1 a 32 caracteres: letras, números, espacio, punto o guion');
      if (!TIPOS_AGENTE.some((t) => t.tipo === cuerpo.tipo)) return error(res, 400, 'Tipo de agente no válido');
      if (AG.lista.some((a) => a.nombre === nombre)) return error(res, 409, 'Ya hay un agente con ese nombre');
      const a = agenteNuevo(nombre, cuerpo.tipo);
      AG.lista.push(a);
      preparar(a);
      return json(res, 200, vistaAgente(a));
    }
    const ma = /^\/api\/agentes\/(\d+)(?:\/(reintentar|encender|apagar|vincular|acceso|acceso\/codigo|preguntar|topes|reglas|eleccion|opciones|icono))?$/.exec(ruta);
    // 63: la «página de OpenAI» de mentira: la prueba marca que la persona ya escribió el código.
    if (ruta_m === 'POST /api/agentes/prueba-dispositivo-hecho') { for (const x of AG.lista) if (x.acceso === 'dispositivo') { x.token = '{auth}'; x.acceso = false; } return json(res, 200, { ok: true }); }
    if (!ma) return error(res, 404, 'No existe esa ruta de la API.');
    const a = AG.lista.find((x) => x.id === Number(ma[1]));
    if (!a) return error(res, 404, 'Ese agente no existe');
    const accion = `${m} ${ma[2] || ''}`;
    if (accion === 'GET ') return json(res, 200, vistaAgente(a));
    if (accion === 'DELETE ') { AG.lista.splice(AG.lista.indexOf(a), 1); CARP.lista.forEach((c) => c.agentes.delete(a.id)); return json(res, 200, { ok: true }); }
    if (accion === 'PUT icono') {
      const ok = ['robot', 'cohete', 'buho', 'zorro', 'gato', 'rayo', 'hoja', 'estrella', 'corazon', 'llama', 'ola', 'montana', 'planeta', 'cerebro', 'codigo', 'escudo', 'libro', 'pincel', 'brujula', 'taza'];
      if (cuerpo.icono && !ok.includes(cuerpo.icono)) return error(res, 400, 'Ese icono o ese color no existe');
      a.icono = cuerpo.icono ? { icono: cuerpo.icono, color: cuerpo.color || 'naranja' } : null;
      for (const s of CH.salas || []) if (s.agentes.some((x) => x.id === a.id)) emitir(s.id, 'estado', estadoSala(s));
      return json(res, 200, a.icono);
    }
    if (accion === 'GET opciones') {
      const lista = a.tipo === 'claude' ? [['fable', 'Fable (el más capaz)'], ['opus', 'Opus'], ['sonnet', 'Sonnet'], ['haiku', 'Haiku (el más rápido)']]
        : a.tipo === 'antigravity' ? [['gemini-helium-high', 'Gemini Helium (High)'], ['gemini-helium-xhigh', 'Gemini Helium (XHigh)'], ['gemini-helium-medium', 'Gemini Helium (Medium)'], ['gemini-helium-low', 'Gemini Helium (Low)'], ['gemini-4-hydrogen-high', 'Gemini Hydrogen (High)'], ['gemini-4-hydrogen-xhigh', 'Gemini Hydrogen (XHigh)'], ['gemini-4-hydrogen-medium', 'Gemini Hydrogen (Medium)'], ['gemini-4-hydrogen-low', 'Gemini Hydrogen (Low)']] : [];
      return json(res, 200, { modelos: lista.map(([id, nombre]) => ({ id, nombre })), agentes: a.tipo === 'antigravity' ? [{ id: 'revisor', nombre: 'Revisa código' }] : [], esfuerzos: opcionesDe(a.tipo).esfuerzos, sugerencias: opcionesDe(a.tipo).modelos });
    }
    if (accion === 'PUT eleccion') {
      const op = opcionesDe(a.tipo);
      if (!op.modelos && !op.contextos.length) return error(res, 400, 'Este agente no deja elegir modelo aquí');
      const modelo = op.modelos ? String(cuerpo.modelo || '').trim() : '', esfuerzo = op.modelos ? String(cuerpo.esfuerzo || '').trim() : '', contexto = String(cuerpo.contexto || '').trim();
      if (contexto && !op.contextos.includes(contexto)) return error(res, 400, 'Ese tamaño de contexto no existe para este agente');
      if (modelo && !/^[A-Za-z0-9._:@/-]{1,100}$/.test(modelo)) return error(res, 400, 'Ese nombre de modelo no es válido: solo letras, números y . _ : / @ -');
      if (esfuerzo && !op.esfuerzos.includes(esfuerzo)) return error(res, 400, 'Ese nivel de esfuerzo no existe para este agente');
      const agente = a.tipo === 'antigravity' ? String(cuerpo.agente || '').trim() : '';
      a.eleccion = { modelo, esfuerzo, agente, contexto };
      for (const s of CH.salas || []) if (s.agentes.some((x) => x.id === a.id)) emitir(s.id, 'estado', estadoSala(s));
      return json(res, 200, a.eleccion);
    }
    if (accion === 'PUT topes') {
      const t = {};
      for (const k of ['tope_5h', 'tope_semana', 'tope_dia']) {
        const x = cuerpo[k];
        if (x === undefined || x === null) t[k] = null;
        else if (!Number.isInteger(x) || x <= 0) return error(res, 400, 'Los topes deben ser números positivos (o vacíos para no limitar)');
        else t[k] = x;
      }
      const u = cuerpo.tope_usd_mes;
      if (u === undefined || u === null) t.tope_usd_mes = null;
      else if (typeof u !== 'number' || !(u >= 0.01 && u <= 100000)) return error(res, 400, 'Los topes deben ser números positivos (o vacíos para no limitar)');
      else t.tope_usd_mes = u;
      t.al_tope = cuerpo.al_tope === undefined ? 'pausar' : cuerpo.al_tope;
      if (!['pausar', 'avisar'].includes(t.al_tope)) return error(res, 400, 'Al llegar al tope se puede «pausar» o «avisar»');
      a.topes = t;
      return json(res, 200, vistaAgente(a));
    }
    if (accion === 'PUT reglas') {
      const texto = typeof cuerpo.texto === 'string' ? cuerpo.texto : '';
      if ([...texto].length > 20000) return error(res, 400, 'Las reglas son demasiado largas (máximo 20 000 caracteres)');
      a.reglas = texto.trim();
      return json(res, 200, vistaAgente(a));
    }
    if (accion === 'POST reintentar') {
      if (a.estado !== 'preparando' && a.estado !== 'error') return error(res, 409, 'Este agente ya está preparado');
      if (a.prep && a.prep.construyendo) return error(res, 409, 'Ya se está preparando');
      preparar(a);
      return json(res, 200, vistaAgente(a));
    }
    if (accion === 'POST encender') {
      if (a.estado === 'preparando' || a.estado === 'error') return error(res, 409, 'Error response from daemon: No such container: crewdeck-agente-' + a.id);
      a.estado = 'funcionando';
      return json(res, 200, vistaAgente(a));
    }
    if (accion === 'POST apagar') {
      if (a.estado === 'preparando' || a.estado === 'error') return error(res, 409, 'Error response from daemon: No such container: crewdeck-agente-' + a.id);
      a.estado = 'detenido';
      return json(res, 200, vistaAgente(a));
    }
    if (accion === 'GET acceso') return json(res, 200, { en_marcha: a.acceso === 'dispositivo', fallo: false, vinculado: !!a.token });
    if ((a.tipo === 'gemini' || a.tipo === 'antigravity') && (accion === 'POST acceso' || accion === 'POST acceso/codigo')) {
      if (a.estado !== 'funcionando') return error(res, 409, 'Enciende el agente antes de vincular la cuenta');
      if (accion === 'POST acceso') { a.acceso = true; a.token = null; return json(res, 200, { enlace: 'https://accounts.google.com/o/oauth2/v2/auth?x=1', codigo: null, pegar_codigo: true }); }
      const valia = a.acceso; a.acceso = false;
      if (!valia) return error(res, 400, 'El inicio de sesión caducó. Pide un enlace nuevo.');
      if (cuerpo.codigo !== '4/0Ab-codigo-google') return error(res, 400, 'Google no aceptó ese código: puede estar incompleto o haber caducado. Pide un enlace nuevo.');
      a.token = '{oauth}';
      return json(res, 200, vistaAgente(a));
    }
    if (a.tipo === 'codex' && accion === 'POST acceso') {
      if (a.estado !== 'funcionando') return error(res, 409, 'Enciende el agente antes de vincular la cuenta');
      a.acceso = 'dispositivo'; a.token = null;
      return json(res, 200, { enlace: 'https://auth.openai.com/codex/device', codigo: 'ABCD-12345', pegar_codigo: false });
    }
    if (['gemini', 'codex', 'antigravity'].includes(a.tipo) && accion === 'DELETE acceso') { a.acceso = false; return json(res, 200, { ok: true }); }
    if (/ acceso$/.test(accion) || accion === 'POST acceso/codigo') {
      if (a.tipo !== 'claude') return error(res, 400, 'Este agente no inicia sesión en Claude');
      if (accion === 'DELETE acceso') { a.acceso = false; return json(res, 200, { ok: true }); }
      if (a.estado !== 'funcionando') return error(res, 409, 'Enciende el agente antes de vincular la cuenta');
      if (accion === 'POST acceso') { a.acceso = true; return json(res, 200, { enlace: 'https://claude.ai/oauth/authorize?code=true&state=x' }); }
      const valia = a.acceso; a.acceso = false;
      if (!valia) return error(res, 400, 'El inicio de sesión caducó. Pide un enlace nuevo.');
      if (cuerpo.codigo !== 'codigo-bueno#x') return error(res, 400, 'Claude no aceptó ese código: puede estar incompleto o haber caducado. Pide un enlace nuevo.');
      a.token = 'sk-ant-oat01-' + 'z'.repeat(60);
      return json(res, 200, vistaAgente(a));
    }
    if (accion === 'POST vincular') {
      if (a.tipo === 'eco') return error(res, 400, 'El agente de prueba no necesita cuenta');
      const t = typeof cuerpo.token === 'string' ? cuerpo.token.trim() : '';
      if (a.tipo === 'claude-local') {
        // 2027-01-02: Claude Code con la IA local (sin clave; Ollama 0.14+, copia del modelo con 64k).
        const s = IAL.servidores().find((x) => x.id === cuerpo.servidor);
        if (!s) return error(res, 400, 'Elige un modelo de tu IA local');
        if (!(s.modelos || []).some((m) => m.nombre === cuerpo.modelo)) return error(res, 400, `El modelo ${cuerpo.modelo} no está bajado en ese Ollama`);
        if (a.estado !== 'funcionando') return error(res, 409, 'Enciende el agente antes de vincularlo');
        a.token = null; a.modelo = cuerpo.modelo;
        a.ia_local = { servidor: s.id, servidor_nombre: s.nombre, url: s.url, modelo: cuerpo.modelo };
        return json(res, 200, vistaAgente(a));
      }
      if (a.tipo === 'opencode' && cuerpo.proveedor === 'ia_local') {
        // 63: OpenCode con la IA local (sin clave). Por el túnel SSH no llega; el modelo tiene que estar bajado.
        const s = IAL.servidores().find((x) => x.id === cuerpo.servidor);
        if (!s) return error(res, 404, 'Ese servidor de IA local no existe');
        if (s.exposicion === 'crewdeck') return error(res, 400, `No se puede: el Ollama «${s.nombre}» solo se alcanza por el túnel SSH de Crewdeck y el contenedor de OpenCode no llega ahí. Úsalo con un agente de IA local (Ajustes → IA local) o ábrelo en la red de casa.`);
        if (!(s.modelos || []).some((m) => m.nombre === cuerpo.modelo)) return error(res, 400, `El modelo ${cuerpo.modelo} no está bajado en ese Ollama`);
        if (a.estado !== 'funcionando') return error(res, 409, 'Enciende el agente antes de vincularlo');
        a.token = null; a.modelo = 'crewdeck/' + cuerpo.modelo;
        a.ia_local = { servidor: s.id, servidor_nombre: s.nombre, url: s.url, modelo: cuerpo.modelo };
        return json(res, 200, vistaAgente(a));
      }
      if (a.tipo === 'opencode') {
        a.ia_local = null;
        const pv = TIPOS_AGENTE.find((x) => x.tipo === 'opencode').proveedores.find((x) => x.id === cuerpo.proveedor);
        if (!pv) return error(res, 400, 'Elige un proveedor de la lista');
        if (!/^[A-Za-z0-9._:@][A-Za-z0-9._:/@-]{0,99}$/.test(cuerpo.modelo || '')) return error(res, 400, `Escribe el modelo (por ejemplo «${pv.ejemplo}»): letras, números y . _ : / @ -`);
        if (t.length < 20 || !t.startsWith(pv.prefijo) || (pv.id === 'openai' && /^sk-(ant|or)-/.test(t))) return error(res, 400, `Esa clave no parece de ${pv.nombre} (empieza por «${pv.prefijo}»). Cópiala entera.`);
        if (/MALA/.test(t)) return error(res, 400, 'La clave no funcionó: invalid x-api-key');
        if (/no-existe/.test(cuerpo.modelo)) return error(res, 400, `La clave no funcionó: Model not found: ${pv.id}/${cuerpo.modelo}`);
        a.token = t; a.modelo = `${pv.id}/${cuerpo.modelo}`;
        return json(res, 200, vistaAgente(a));
      }
      const pre = { gemini: 'AIza', antigravity: 'AIza', codex: 'sk-', deepseek: 'sk-', muse: '' }[a.tipo] ?? 'sk-ant-oat';
      if (t.length < 20 || t.length > 400 || /\s/.test(t) || !t.startsWith(pre)) return error(res, 400, a.tipo === 'claude' ? 'Ese token no parece válido. Cópialo entero.' : `Esa clave no parece válida (la de este servicio empieza por «${pre}»). Cópiala entera.`);
      if (/MALA/.test(t)) return error(res, 400, 'La clave no funcionó: API key not valid. Please pass a valid API key.');
      if (a.estado !== 'funcionando') return error(res, 409, 'Enciende el agente antes de vincular la cuenta');
      a.token = t;
      return json(res, 200, vistaAgente(a));
    }
    if (accion === 'DELETE vincular') {
      if (a.estado !== 'funcionando') return error(res, 409, 'Error response from daemon: container crewdeck-agente-' + a.id + ' is not running');
      a.token = null; a.ia_local = null;
      return json(res, 200, vistaAgente(a));
    }
    if (accion === 'POST preguntar') {
      const texto = typeof cuerpo.texto === 'string' ? cuerpo.texto.trim() : '';
      if (!texto) return error(res, 400, 'Escribe una pregunta');
      if (a.estado !== 'funcionando') return error(res, 409, 'El agente está apagado');
      if (a.tipo !== 'eco' && !a.local && !a.token) return error(res, 409, 'Primero vincula la cuenta del agente');
      const pausa = pausaDe(a);
      let avisoTope = null;
      if (pausa && a.topes.al_tope === 'pausar') return error(res, 429, `${pausa[0]} y está en pausa.`, { pausa: { motivo: pausa[0], reanuda: pausa[1] } });
      if (pausa) avisoTope = `${pausa[0]}; sigue respondiendo porque está configurado para solo avisar.`;
      if (a.respondiendo) return error(res, 409, 'El agente está respondiendo otra pregunta');
      a.respondiendo = true;
      const ms = a.tipo === 'eco' ? 300 : 2500 + Math.round(Math.random() * 1500);
      await new Promise((ok) => setTimeout(ok, ms));
      a.respondiendo = false;
      if (!AG.lista.includes(a)) return error(res, 502, 'El agente no respondió bien: el contenedor ya no existe');
      const cmd = a.tipo === 'eco' && ecoComando(a, texto);
      const r = cmd ? { ...cmd, coste_usd: 0, duracion_ms: 1 } : a.tipo === 'eco'
        ? { texto: 'Eco: ' + texto, coste_usd: 0, duracion_ms: 1, error: false }
        : /error/i.test(texto)
          ? { texto: 'Invalid API key · Please run /login', coste_usd: 0, duracion_ms: ms, error: true }
          : { texto: `Respuesta inventada por la API falsa a «${texto.slice(0, 80)}».\n\nEn el núcleo real aquí llega el resultado de claude -p.`, coste_usd: 0.0123, duracion_ms: ms, error: false };
      if (a.tipo === 'opencode' && !r.error) r.tokens = 1250;
      a.preguntas++;
      a.tokens = (a.tokens || 0) + (r.tokens || 0);
      a.coste_usd += r.coste_usd;
      a.ultima_respuesta = ahora();
      a.turnos.push({ t: ahora(), usd: r.coste_usd, error: r.error });
      if (avisoTope) r.aviso = avisoTope;
      return json(res, 200, r);
    }
    return error(res, 405, 'Método no permitido.');
  }

  // ---- Hito 5: reglas generales y carpetas ----
  if (ruta === '/api/reglas' || ruta === '/api/carpetas' || ruta.startsWith('/api/carpetas/')) {
    if (yo.rol !== 'administrador') return error(res, 403, 'Esto solo lo puede hacer un administrador');
    if (ruta_m === 'GET /api/reglas') return json(res, 200, { texto: REGLAS.texto === null ? PLANTILLA_REGLAS : REGLAS.texto, plantilla: REGLAS.texto === null });
    if (ruta_m === 'PUT /api/reglas') {
      const texto = typeof cuerpo.texto === 'string' ? cuerpo.texto : '';
      if ([...texto].length > 20000) return error(res, 400, 'Las reglas son demasiado largas (máximo 20 000 caracteres)');
      REGLAS.texto = texto.trim();
      return json(res, 200, { texto: REGLAS.texto, plantilla: false });
    }
    if (ruta_m === 'GET /api/carpetas') return json(res, 200, vistaCarpetas());
    if (ruta_m === 'GET /api/carpetas/explorar') {
      const q = new URL(req.url, 'http://x').searchParams.get('ruta');
      const r = normalizar(q === null ? '/' : q);
      if (!r || !(r in FS)) return error(res, 404, 'Esa carpeta no existe');
      const padre = r === '/' ? null : r.slice(0, r.lastIndexOf('/')) || '/';
      return json(res, 200, { ruta: r, padre, se_puede_dar: !validarRuta(r), carpetas: [...FS[r]].sort((x, y) => x.toLowerCase().localeCompare(y.toLowerCase())) });
    }
    if (ruta_m === 'POST /api/carpetas') {
      const nombre = typeof cuerpo.nombre === 'string' ? cuerpo.nombre.trim().toLowerCase() : '';
      if (!/^[a-z0-9_][a-z0-9_-]{0,39}$/.test(nombre)) return error(res, 400, 'El nombre debe tener de 1 a 40 caracteres: letras sin acentos, números, guion o guion bajo');
      const malo = validarRuta(cuerpo.ruta);
      if (malo) return error(res, 400, malo);
      if (CARP.lista.some((c) => c.nombre === nombre)) return error(res, 409, 'Ya hay una carpeta con ese nombre');
      CARP.lista.push({ id: CARP.sig++, nombre, ruta: normalizar(cuerpo.ruta), agentes: new Map() });
      return json(res, 200, vistaCarpetas());
    }
    const mc = /^\/api\/carpetas\/(\d+)(?:\/agentes\/(\d+))?$/.exec(ruta);
    if (!mc) return error(res, 404, 'No existe esa ruta de la API.');
    const c = CARP.lista.find((x) => x.id === Number(mc[1]));
    if (!c) return error(res, 404, 'Esa carpeta no existe');
    const ocupados = (ids) => ids.some((id) => (AG.lista.find((a) => a.id === id) || {}).respondiendo);
    if (!mc[2]) {
      if (m !== 'DELETE') return error(res, 405, 'Método no permitido.');
      if (ocupados([...c.agentes.keys()])) return error(res, 409, 'Un agente está respondiendo; espera a que termine para cambiar sus carpetas');
      const habia = c.agentes.size;
      CARP.lista.splice(CARP.lista.indexOf(c), 1);
      if (habia) await recrear();
      return json(res, 200, vistaCarpetas());
    }
    const ag = AG.lista.find((x) => x.id === Number(mc[2]));
    if (!ag) return error(res, 404, 'Ese agente no existe');
    if (m === 'PUT' && !['ro', 'rw'].includes(cuerpo.permiso)) return error(res, 400, 'El permiso es «ro» (solo lectura) o «rw» (lectura y escritura)');
    if (m !== 'PUT' && m !== 'DELETE') return error(res, 405, 'Método no permitido.');
    if (ag.respondiendo) return error(res, 409, 'Un agente está respondiendo; espera a que termine para cambiar sus carpetas');
    if (m === 'PUT') c.agentes.set(ag.id, cuerpo.permiso); else c.agentes.delete(ag.id);
    if (ag.estado === 'funcionando' || ag.estado === 'detenido') await recrear();
    return json(res, 200, vistaCarpetas());
  }

  // ---- Hito 6: memoria compartida y repositorios ----
  if (ruta.startsWith('/api/memoria') || ruta === '/api/repos' || ruta.startsWith('/api/repos/')) {
    if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede gestionar la memoria y los repositorios');
    if (ruta_m === 'GET /api/memoria') return json(res, 200, { archivos: [...MEM.entries()].sort((a, b) => a[0].localeCompare(b[0])).map(([r, x]) => ({ ruta: r, tamano: Buffer.byteLength(x.texto), modificado: x.modificado })), pendientes: memPendientes() });
    if (ruta_m === 'GET /api/memoria/archivo') {
      const rel = memRuta(new URL(req.url, 'http://x').searchParams.get('ruta'));
      if (!rel) return error(res, 400, 'Ruta no válida: solo archivos .md o .txt dentro de la memoria, sin «..» ni ocultos');
      const x = MEM.get(rel);
      if (!x) return error(res, 404, 'Ese archivo no existe');
      return json(res, 200, { ruta: rel, texto: x.texto, historial: x.hist });
    }
    if (ruta_m === 'PUT /api/memoria/archivo') {
      const rel = memRuta(cuerpo.ruta);
      if (!rel) return error(res, 400, 'Ruta no válida: solo archivos .md o .txt dentro de la memoria, sin «..» ni ocultos');
      if (typeof cuerpo.texto !== 'string') return error(res, 400, 'Falta el texto');
      if (cuerpo.texto.length > 1000000) return error(res, 413, 'El texto es demasiado largo');
      memGuardar(rel, cuerpo.texto, `Web (${yo.usuario})`);
      return json(res, 200, { ok: true, ruta: rel });
    }
    if (ruta_m === 'GET /api/memoria/historial') return json(res, 200, MEMH.todo.slice(0, 50));
    if (ruta_m === 'POST /api/memoria/guardar') return json(res, 200, { ok: true, cambios: false });
    if (ruta_m === 'GET /api/repos') return json(res, 200, vistaRepos());
    if (ruta_m === 'POST /api/repos') {
      const nombre = typeof cuerpo.nombre === 'string' ? cuerpo.nombre.trim().toLowerCase() : '';
      if (!/^[a-z0-9][a-z0-9_-]{0,39}$/.test(nombre)) return error(res, 400, 'El nombre debe tener de 1 a 40 caracteres: letras sin acentos, números, guion o guion bajo');
      let url = typeof cuerpo.url === 'string' && cuerpo.url.trim() ? cuerpo.url.trim() : null;
      const fjd = !url && !cuerpo.solo_local ? FJ.destino() : null;   // encargo 66: se crea en Forgejo y se conecta solo
      if (url && !URL_OK(url)) return error(res, 400, 'La dirección debe ser https://servidor/usuario/repo (sin usuario ni token dentro: el token va en su campo)');
      const token = typeof cuerpo.token === 'string' && cuerpo.token.trim() ? cuerpo.token.trim() : null;
      if (token && (token.length < 8 || /\s/.test(token))) return error(res, 400, 'Ese token no parece válido');
      if (token && !url) return error(res, 400, 'Un repositorio solo local no usa token');
      if (REPOS.lista.some((r) => r.nombre === nombre)) return error(res, 409, 'Ya hay un repositorio con ese nombre');
      await new Promise((ok) => setTimeout(ok, 2500));
      if (url && /privado/.test(url) && !token) return error(res, 502, "No se pudo preparar el repositorio: fatal: could not read Username for 'https://forgejo.example': terminal prompts disabled");
      // Encargo 66b: falla lo local después de crearlo en Forgejo; el núcleo lo borra allí y lo dice.
      if (fjd && /rompe/.test(nombre)) return error(res, 502, 'No se pudo preparar el repositorio: Ya existe una carpeta con ese nombre en los repositorios de Crewdeck (se deshizo el repositorio en Forgejo)');
      if (fjd) { url = `${fjd.base}/${fjd.admin}/${nombre}.git`; }
      REPOS.lista.push({ id: REPOS.sig++, nombre, url, token: !!token || !!fjd, agentes: new Set(), sin_subir: [], commits: url ? commitsFalsos(6, ahora() - 86400) : [] });
      return json(res, 200, vistaRepos());
    }
    const mr = /^\/api\/repos\/(\d+)(?:\/(token|traer|subir|agentes)(?:\/(\d+))?)?$/.exec(ruta);
    if (!mr) return error(res, 404, 'No existe esa ruta de la API.');
    const r = REPOS.lista.find((x) => x.id === Number(mr[1]));
    if (!r) return error(res, 404, 'Ese repositorio no existe');
    const que = mr[2];
    if (!que) {
      if (m !== 'DELETE') return error(res, 405, 'Método no permitido.');
      const habia = r.agentes.size;
      REPOS.lista.splice(REPOS.lista.indexOf(r), 1);
      if (habia) await recrear();
      return json(res, 200, vistaRepos());
    }
    if (que === 'token') {
      if (!r.url) return error(res, 400, 'Un repositorio solo local no usa token');
      if (m === 'DELETE') { r.token = false; return json(res, 200, vistaRepos()); }
      if (m !== 'PUT') return error(res, 405, 'Método no permitido.');
      const t = typeof cuerpo.token === 'string' ? cuerpo.token.trim() : '';
      if (t.length < 8 || /\s/.test(t)) return error(res, 400, 'Ese token no parece válido');
      r.token = true;
      return json(res, 200, vistaRepos());
    }
    if (que === 'traer') {
      if (m !== 'POST') return error(res, 405, 'Método no permitido.');
      if (!r.url) return error(res, 400, 'Este repositorio es solo local: no hay servidor del que traer');
      await new Promise((ok) => setTimeout(ok, 900));
      r.commits.unshift({ id: crypto.randomBytes(4).toString('hex').slice(0, 7), momento: ahora() - 600, autor: 'lucas', mensaje: 'Cambio hecho en el servidor' });
      return json(res, 200, { mensaje: 'Listo: los agentes ya pueden bajar los cambios con git pull', repos: vistaRepos() });
    }
    if (que === 'subir') {
      if (m !== 'POST') return error(res, 405, 'Método no permitido.');
      const rama = String(cuerpo.rama || '');
      if (!r.sin_subir.includes(rama)) return error(res, 409, 'La rama del agente no sigue a la de Crewdeck: pide al agente que haga git pull y vuelva a intentarlo');
      if (r.url && !r.token) return error(res, 409, 'Este repositorio no tiene token: añádelo para poder subir');
      await new Promise((ok) => setTimeout(ok, 1200));
      r.sin_subir = r.sin_subir.filter((x) => x !== rama);
      return json(res, 200, { mensaje: r.url ? `Rama «${rama}» subida` : `Rama «${rama}» guardada en el repositorio local`, repos: vistaRepos() });
    }
    const ag = AG.lista.find((x) => x.id === Number(mr[3]));
    if (!ag) return error(res, 404, 'Ese agente no existe');
    if (m !== 'PUT' && m !== 'DELETE') return error(res, 405, 'Método no permitido.');
    if (ag.respondiendo) return error(res, 409, 'Un agente está respondiendo; espera a que termine para cambiar sus repositorios');
    if (m === 'PUT') r.agentes.add(ag.id); else r.agentes.delete(ag.id);
    if (ag.estado === 'funcionando' || ag.estado === 'detenido') await recrear();
    return json(res, 200, vistaRepos());
  }

  // ---- Hito 7: chat ----
  if (TERM.apiTerminal(req, res, ruta, m, cuerpo, yo)) return;
  if (await APR.apiAprobaciones(req, res, ruta, m, cuerpo, yo)) return;
  if (ruta_m === 'GET /api/eventos') {   // canal único de la pestaña: avisos y, con ?sala=N, lo de esa sala
    if (!yo) return error(res, 401, 'Inicia sesión.');
    const q = new URL(req.url, 'http://x').searchParams.get('sala'), s = q === null ? null : salaDe(q);
    if (q !== null && !s) return error(res, 404, 'Esa sala no existe');
    if (s && yo.rol !== 'administrador' && !(yo.rol === 'miembro' && (s.miembros || []).includes(yo.id))) return error(res, 403, 'No tienes acceso a esta sala: pídeselo a un administrador');
    res.writeHead(200, { 'Content-Type': 'text/event-stream', 'Cache-Control': 'no-cache', Connection: 'keep-alive', 'X-Accel-Buffering': 'no' });
    res.write(': hola\n\n');
    ACC.suscribirAvisos(req, res, yo);
    VMS.suscribir(req, res, yo);
    if (s) suscribirSala(req, res, s);
    const latido = setInterval(() => res.write(': latido\n\n'), 15000);
    req.on('close', () => clearInterval(latido));
    return;
  }
  if (await ACC.apiAccesos(req, res, ruta, m, cuerpo, yo)) return;
  if (await TG.apiTelegram(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (await SEG.apiSeguridad(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (await TU.apiTunel(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (await NT.apiNotas(req, res, ruta, m, cuerpo, yo)) return;
  if (await AND.apiAndroid(req, res, ruta, m, cuerpo, yo)) return;
  if (await AAP.apiAndroidApps(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (await VMS.apiVms(req, res, ruta, m, cuerpo, yo)) return;
  if (await DSP.apiDespliegues(req, res, ruta, m, cuerpo, yo)) return;
  if (await NUB.apiNubes(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (await TAR.apiTareas(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (await RSP.apiRespaldos(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (await VPN.apiVpn(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (await SED.apiSedes(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (await SINC.apiSincronizar(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (await TSC.apiTailscale(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (await DISP.apiDispositivos(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (await COMP.apiComplementos(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (await FJ.apiForgejo(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (await DLN.apiDlna(req, res, ruta, m, cuerpo, yo)) return;
  if (await BIA.apiBusquedaIa(req, res, ruta, m, cuerpo, yo, new URL(req.url, 'http://x').searchParams)) return;
  if (await IAL.apiIaLocal(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (await DET.apiDetalles(req, res, ruta, m, cuerpo, yo, (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (await MON.apiMonitoreo(req, res, ruta, m, cuerpo, yo || AND.comoMonitor(req, ruta, m), (c) => !!yo && typeof c === 'string' && hash(c, yo.sal) === yo.hash)) return;
  if (await EQ.apiEquipos(req, res, ruta, m, cuerpo, yo)) return;
  if (await revisarContenedor(req, res, ruta, m, cuerpo, yo)) return;
  if (await apiDocker(req, res, ruta, m, cuerpo, yo)) return;
  if (await apiTienda(req, res, ruta, m, cuerpo, yo)) return;
  if (await apiDiscos(req, res, ruta, m, cuerpo, yo, exigir)) return;
  if (await AR.apiArchivos(req, res, ruta, m, cuerpo, yo)) return;
  if (await SMB.apiSmb(req, res, ruta, m, cuerpo, yo)) return;

  if (ruta === '/api/yo/fijadas') {
    if (!yo) return error(res, 401, 'Inicia sesión');
    const F = (global.FIJADAS = global.FIJADAS || {}), l = F[yo.id] || [];
    if (m === 'PUT') { const n = l.filter((x) => x !== cuerpo.sala); if (cuerpo.fijada) n.unshift(cuerpo.sala); F[yo.id] = n; }
    return json(res, 200, { salas: F[yo.id] || [] });
  }
  if (ruta === '/api/salas' || ruta.startsWith('/api/salas/') || ruta === '/api/adjuntos' || ruta.startsWith('/api/adjuntos/')) {
    if (yo.rol === 'invitado') return error(res, 403, 'Los invitados no usan las salas');
    if (yo.rol !== 'administrador' && yo.rol !== 'miembro') return error(res, 403, 'Solo un administrador puede usar el chat');
    const admin = yo.rol === 'administrador';
    const mia = (s) => admin || (s.miembros || []).includes(yo.id);
    const vista = (s) => (admin ? { ...estadoSala(s), miembros: [...(s.miembros || [])] } : estadoSala(s));
    const miembroPuede = ruta_m === 'GET /api/salas' || ruta_m === 'POST /api/adjuntos' || /^GET \/api\/adjuntos\/[^/]+$/.test(ruta_m)
      || /^(GET \/api\/salas\/\d+\/(mensajes|eventos|exportar)|POST \/api\/salas\/\d+\/(mensajes|reanudar))$/.test(ruta_m);
    if (!admin && !miembroPuede) return error(res, 403, 'Eso solo lo puede hacer un administrador');
    if (ruta_m === 'GET /api/salas') {
      return json(res, 200, CH.salas.filter(mia).map((s) => { const u = CH.msgs.filter((m) => m.sala === s.id).pop(); if (!u) return { ...vista(s), ultimo: null }; const { adjuntos, ...ult } = vistaMensaje(u); return { ...vista(s), ultimo: ult }; })
        .sort((x, y) => (y.ultimo ? y.ultimo.momento : 0) - (x.ultimo ? x.ultimo.momento : 0)));
    }
    const idsAgentes = (v) => Array.isArray(v) && v.every((x) => Number.isInteger(x) && AG.lista.some((a) => a.id === x));
    if (ruta_m === 'POST /api/salas') {
      if (!nombreSalaOk(cuerpo.nombre)) return error(res, 400, 'El nombre de la sala debe tener de 1 a 60 caracteres');
      if (!idsAgentes(cuerpo.agentes || [])) return error(res, 400, 'Algún agente no existe');
      if (CH.salas.some((s) => s.nombre === cuerpo.nombre.trim())) return error(res, 409, 'Ya hay una sala con ese nombre');
      return json(res, 200, estadoSala(nuevaSala(cuerpo.nombre.trim(), cuerpo.agentes || [])));
    }
    if (ruta_m === 'GET /api/salas/exportar') {
      const canales = {}, mensajes = [];
      for (const s of CH.salas) {
        canales['s' + s.id] = s.nombre;
        for (const x of CH.msgs.filter((y) => y.sala === s.id)) {
          const v = vistaMensaje(x);
          mensajes.push({ ts: v.momento, canal: 's' + s.id, de: v.de.nombre, de_tipo: v.de.tipo, texto: v.texto, tipo: v.tipo, archivos: v.adjuntos });
        }
      }
      const t = Buffer.from(JSON.stringify({ formato: 'crewdeck-chats-1', nombre: 'Crewdeck', canales, mensajes }));
      res.writeHead(200, { 'Content-Type': 'application/json; charset=utf-8', 'Content-Length': t.length, 'Content-Disposition': `attachment; filename="crewdeck-chats-${new Date().toISOString().slice(0, 10)}.json"` });
      return res.end(t);
    }
    if (ruta_m === 'POST /api/salas/importar') {
      if (!nombreSalaOk(cuerpo.nombre)) return error(res, 400, 'El nombre de la sala debe tener de 1 a 60 caracteres');
      if (!Array.isArray(cuerpo.mensajes)) return error(res, 400, 'Faltan los mensajes');
      const base = cuerpo.nombre.trim(), canales = cuerpo.canales && typeof cuerpo.canales === 'object' ? cuerpo.canales : {};
      const salas = new Map(), pendientes = [];
      const titulo = (c) => [...(c === 'sala' ? base : `${base} · ${canales[c] || c}`)].slice(0, 60).join('');
      for (const m of cuerpo.mensajes) { const c = (m && m.canal) || 'sala'; if (!salas.has(c)) { if (CH.salas.some((s) => s.nombre === titulo(c))) return error(res, 409, `Ya hay una sala llamada «${titulo(c)}»`); salas.set(c, null); } }
      let n = 0;
      for (const m of cuerpo.mensajes) {
        if (!m || typeof m.de !== 'string' || typeof m.ts !== 'number') continue;
        const c = m.canal || 'sala';
        if (!salas.get(c)) salas.set(c, nuevaSala(titulo(c), []));
        const s = salas.get(c), de = m.de.trim();
        const tipo = ['usuario', 'agente', 'sistema'].includes(m.de_tipo) ? m.de_tipo : de === 'sistema' ? 'sistema' : (de.toLowerCase() === yo.usuario.toLowerCase() || de === 'lucas' || de === 'usuario') ? 'usuario' : 'agente';
        const adj = [];
        for (const a of Array.isArray(m.archivos) ? m.archivos : []) {
          if (!a || !idAdjuntoOk(String(a.id)) || CH.adj.has(a.id)) continue;
          const nom = nombreArchivo(a.nombre);
          CH.adj.set(a.id, { id: a.id, nombre: nom, tipo: a.tipo || mimeDe(nom), tam: a.tam || 0, datos: null, importado: true });
          adj.push(a.id); pendientes.push(a.id);
        }
        publicar(s, { momento: m.ts < 1e11 ? m.ts * 1000 : m.ts, de: { tipo, id: null, nombre: [...de].slice(0, 40).join('').replace(/^./, (x) => x.toUpperCase()) },
          texto: typeof m.texto === 'string' ? m.texto : '', tipo: ['sistema', 'error'].includes(m.tipo) ? m.tipo : 'mensaje', importado: true, callado: true }, adj);
        n++;
      }
      return json(res, 200, { salas: [...salas].filter(([, s]) => s).map(([canal, s]) => ({ canal, id: s.id })), mensajes: n, adjuntos_pendientes: pendientes });
    }
    if (ruta_m === 'POST /api/adjuntos') {
      if (!Buffer.isBuffer(cuerpo) || !cuerpo.length) return error(res, 413, 'El archivo está vacío o pasa de 200 MB');
      const nom = nombreArchivo(new URL(req.url, 'http://x').searchParams.get('nombre'));
      const x = { id: idAdjunto(nom), nombre: nom, tipo: mimeDe(nom), tam: cuerpo.length, datos: cuerpo, subio: yo.id };
      CH.adj.set(x.id, x);
      return json(res, 200, { adjunto: { id: x.id, nombre: x.nombre, tipo: x.tipo, tam: x.tam } });
    }
    const mj = /^\/api\/adjuntos\/([^/]+)$/.exec(ruta);
    if (mj) {
      const id = decodeURIComponent(mj[1]), x = idAdjuntoOk(id) && CH.adj.get(id);
      if (m === 'GET') {
        if (!x) return error(res, 404, 'Ese archivo no existe');
        if (!admin && x.subio !== yo.id && !CH.msgs.some((y) => y.adjuntos.includes(id) && mia(salaDe(y.sala) || {}))) return error(res, 403, 'No tienes acceso a esta sala: pídeselo a un administrador');
        if (!x.datos) return error(res, 404, 'Falta el archivo (¿no se importó todavía?)');
        const linea = (x.tipo.startsWith('image/') && x.tipo !== 'image/svg+xml') || x.tipo.startsWith('video/') || x.tipo.startsWith('audio/');
        res.writeHead(200, { 'Content-Type': linea ? x.tipo : 'application/octet-stream', 'Content-Length': x.datos.length, 'X-Content-Type-Options': 'nosniff',
          'Content-Disposition': `${linea ? 'inline' : 'attachment'}; filename*=UTF-8''${encodeURIComponent(x.nombre)}` });
        return res.end(x.datos);
      }
      if (m === 'PUT') {
        if (!Buffer.isBuffer(cuerpo)) return error(res, 400, 'Archivo no válido');
        if (!x || !x.importado) return error(res, 404, 'Ese adjunto no está en ningún mensaje importado');
        if (x.datos) return error(res, 409, 'Ese adjunto ya tiene su archivo');
        x.datos = cuerpo; x.tam = cuerpo.length;
        return json(res, 200, { ok: true });
      }
      return error(res, 405, 'Método no permitido.');
    }
    const ms = /^\/api\/salas\/(\d+)(?:\/(mensajes|reanudar|eventos|exportar))?$/.exec(ruta);
    const s = ms && salaDe(ms[1]);
    if (ms && !s) return error(res, 404, 'Esa sala no existe');
    if (!ms) return error(res, 404, 'No existe esa ruta de la API.');
    if (!mia(s)) return error(res, 403, 'No tienes acceso a esta sala: pídeselo a un administrador');
    const accion = `${m} ${ms[2] || ''}`;
    if (accion === 'PATCH ') {
      if (cuerpo.nombre !== undefined) {
        if (!nombreSalaOk(cuerpo.nombre)) return error(res, 400, 'El nombre de la sala debe tener de 1 a 60 caracteres');
        if (CH.salas.some((x) => x !== s && x.nombre === cuerpo.nombre.trim())) return error(res, 409, 'Ya hay una sala con ese nombre');
      }
      if (cuerpo.agentes !== undefined && !idsAgentes(cuerpo.agentes)) return error(res, 400, 'Algún agente no existe');
      let miembros = null;
      if (cuerpo.miembros !== undefined) {
        if (!Array.isArray(cuerpo.miembros) || !cuerpo.miembros.every(Number.isInteger)) return error(res, 400, 'Lista de miembros no válida');
        const us = [...E.usuarios.values()];
        for (const id of cuerpo.miembros) {
          const u = us.find((x) => x.id === id);
          if (!u) return error(res, 400, `No existe el usuario ${id}`);
          if (u.rol === 'administrador') return error(res, 400, `${u.usuario} es administrador: ya puede usar todas las salas`);
          if (u.rol !== 'miembro') return error(res, 400, `${u.usuario} es invitado: los invitados no usan las salas`);
        }
        miembros = [...new Set(cuerpo.miembros)];
      }
      if (cuerpo.max_seguidos !== undefined && !(Number.isInteger(cuerpo.max_seguidos) && cuerpo.max_seguidos >= 1 && cuerpo.max_seguidos <= 100)) return error(res, 400, 'El tope de turnos seguidos debe ser de 1 a 100');
      if (cuerpo.nombre !== undefined) s.nombre = cuerpo.nombre.trim();
      if (cuerpo.agentes !== undefined) ponerAgentes(s, cuerpo.agentes);
      if (cuerpo.max_seguidos !== undefined) s.max_seguidos = cuerpo.max_seguidos;
      if (cuerpo.contexto !== undefined) {
        const c = cuerpo.contexto || {}, todosLos = Object.values(CONTEXTOS).flat();
        if (c.todos && !todosLos.includes(c.todos)) return error(res, 400, 'Ese tamaño de contexto no existe');
        const ags = {};
        for (const [k, v] of Object.entries(c.agentes || {})) {
          if (!v) continue;
          const a = AG.lista.find((x) => x.id === Number(k));
          if (!a) return error(res, 400, 'Ese agente no existe');
          if (!contextosDe(a.tipo).includes(v)) return error(res, 400, 'Ese tamaño de contexto no existe para ese agente');
          ags[k] = v;
        }
        s.contexto = { todos: c.todos || '', agentes: ags };
      }
      if (miembros) s.miembros = miembros;
      emitirEstado(s);
      return json(res, 200, vista(s));
    }
    if (accion === 'DELETE ') {
      CH.salas.splice(CH.salas.indexOf(s), 1);
      for (const x of CH.msgs.filter((y) => y.sala === s.id)) for (const id of x.adjuntos) CH.adj.delete(id);
      CH.msgs = CH.msgs.filter((y) => y.sala !== s.id);
      for (const k of [...CH.pend]) if (k.startsWith(s.id + ':')) CH.pend.delete(k);
      for (const r of CH.subs.get(s.id) || []) r.end();
      CH.subs.delete(s.id);
      return json(res, 200, { ok: true });
    }
    if (accion === 'GET mensajes') {
      const q = new URL(req.url, 'http://x').searchParams;
      const limite = Math.min(500, Math.max(1, Number(q.get('limite')) || 100)), antes = Number(q.get('antes')) || Infinity;
      const v = CH.msgs.filter((x) => x.sala === s.id && x.id < antes).slice(-limite);
      return json(res, 200, { mensajes: v.map(vistaMensaje), hay_mas: v.length === limite });
    }
    if (accion === 'POST mensajes') {
      const texto = typeof cuerpo.texto === 'string' ? cuerpo.texto.trim() : '';
      const adj = Array.isArray(cuerpo.adjuntos) ? cuerpo.adjuntos.filter((id) => typeof id === 'string' && CH.adj.has(id)) : [];
      if ((!texto && !adj.length) || texto.length > 100000) return error(res, 400, 'Escribe un mensaje');
      const ags = agentesSala(s);
      const para = (Array.isArray(cuerpo.para) ? cuerpo.para : []).filter((x) => ags.some((y) => y.id === x));
      for (const x of mencionados(texto, ags, null)) if (!para.includes(x)) para.push(x);
      if (!para.length && ags.length) para.push(ags[0].id);
      s.seguidos = 0; s.pausada = false;
      const msj = publicar(s, { de: { tipo: 'usuario', id: yo.id, nombre: yo.usuario }, para, texto }, adj);
      for (const x of para) despertar(s, x);
      emitirEstado(s);
      return json(res, 200, { mensaje: vistaMensaje(msj) });
    }
    if (accion === 'POST reanudar') {
      s.seguidos = 0; s.pausada = false;
      const u = CH.msgs.filter((x) => x.sala === s.id && x.de.tipo === 'agente').pop();
      sistemaSala(s, 'Sala reanudada.');
      for (const x of u ? u.para : []) despertar(s, x);
      emitirEstado(s);
      return json(res, 200, estadoSala(s));
    }
    if (accion === 'GET eventos') {
      res.writeHead(200, { 'Content-Type': 'text/event-stream', 'Cache-Control': 'no-cache', Connection: 'keep-alive', 'X-Accel-Buffering': 'no' });
      suscribirSala(req, res, s);
      const latido = setInterval(() => res.write(': latido\n\n'), 15000);
      req.on('close', () => clearInterval(latido));
      return;
    }
    if (accion === 'GET exportar') {
      const nom = [...s.nombre].map((c) => (/[\p{L}\p{N}]/u.test(c) ? c : '-')).join('');
      const t = Buffer.from(exportarSala(s));
      res.writeHead(200, { 'Content-Type': 'text/markdown; charset=utf-8', 'Content-Length': t.length, 'Content-Disposition': `attachment; filename*=UTF-8''${encodeURIComponent(nom)}.md` });
      return res.end(t);
    }
    return error(res, 405, 'Método no permitido.');
  }

  const existe = una || ['/api/salud', '/api/estado', '/api/primer-arranque', '/api/sesion', '/api/yo', '/api/sistema', '/api/yo/contrasena', '/api/yo/totp', '/api/yo/totp/preparar', '/api/yo/totp/activar', '/api/yo/sesiones'].includes(ruta);
  return existe ? error(res, 405, 'Método no permitido.') : error(res, 404, 'No existe esa ruta de la API.');
}

// ---- Archivos de web/ ----
const TIPOS = { '.html': 'text/html; charset=utf-8', '.css': 'text/css; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.svg': 'image/svg+xml', '.png': 'image/png', '.ico': 'image/x-icon', '.json': 'application/json', '.webmanifest': 'application/manifest+json', '.woff2': 'font/woff2', '.mjs': 'text/javascript; charset=utf-8' };
// La misma política que web.rs (sin ws/frames de apps), para que las pruebas vean lo que bloquearía el navegador.
const CSP = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; connect-src 'self' blob:; frame-src 'self'; worker-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";
function estatico(req, res, ruta) {
  if (req.method !== 'GET' && req.method !== 'HEAD') { res.writeHead(405); return res.end(); }
  let rel;
  try { rel = decodeURIComponent(ruta); } catch (e) { res.writeHead(400); return res.end(); }
  if (rel === '/chat' || rel === '/chat/') {
    const html = fs.readFileSync(path.join(WEB, 'index.html'), 'utf8')
      .replace('<title>Crewdeck</title>', '<title>Crewdeck Chat</title>\n<link rel="manifest" href="/chat.webmanifest">\n<meta name="theme-color" content="#262624">\n<link rel="icon" href="/iconos/chat.svg" type="image/svg+xml">\n<link rel="apple-touch-icon" href="/iconos/chat-192.png">')
      .split('href="estilo.css').join('href="/estilo.css').split('src="app.js').join('src="/app.js').replace('Cargando Crewdeck…', 'Cargando Crewdeck Chat…');
    res.writeHead(200, { 'Content-Type': TIPOS['.html'], 'Cache-Control': 'no-cache', 'X-Content-Type-Options': 'nosniff', 'Content-Security-Policy': CSP });
    return res.end(req.method === 'HEAD' ? undefined : html);
  }
  // --pwa: el panel lleva su manifest, como web.rs por el dominio del panel con la PWA activada.
  if (opcion('pwa') && (rel === '/' || rel === '/index.html')) {
    const html = fs.readFileSync(path.join(WEB, 'index.html'), 'utf8').replace('<title>Crewdeck</title>', '<title>Crewdeck</title>\n<link rel="manifest" href="/crewdeck.webmanifest" crossorigin="use-credentials">\n<link rel="apple-touch-icon" href="/iconos/crewdeck-180.png">');
    res.writeHead(200, { 'Content-Type': TIPOS['.html'], 'Cache-Control': 'no-cache', 'X-Content-Type-Options': 'nosniff', 'Content-Security-Policy': CSP });
    return res.end(req.method === 'HEAD' ? undefined : html);
  }
  if (rel.endsWith('/')) rel += 'index.html';
  const archivo = path.resolve(WEB, '.' + rel);
  if (archivo !== WEB && !archivo.startsWith(WEB + path.sep)) { res.writeHead(403); return res.end(); }
  fs.stat(archivo, (e, st) => {
    if (e || !st.isFile()) { res.writeHead(404, { 'Content-Type': 'text/plain; charset=utf-8' }); return res.end('No encontrado'); }
    res.writeHead(200, { 'Content-Type': TIPOS[path.extname(archivo)] || 'application/octet-stream', 'Content-Length': st.size, 'Cache-Control': 'no-cache', 'X-Content-Type-Options': 'nosniff',
      ...(path.extname(archivo) === '.html' ? { 'Content-Security-Policy': CSP } : {}) });
    if (req.method === 'HEAD') return res.end();
    fs.createReadStream(archivo).pipe(res);
  });
}

const servidor = http.createServer((req, res) => {
  const ruta = (req.url || '/').split('?')[0];
  const lento = opcion('lento') && ruta.startsWith('/api/') ? 600 : 0;
  setTimeout(() => {
    if (ruta.startsWith('/api/')) {
      api(req, res, ruta).catch((e) => { console.error(e); if (!res.headersSent) error(res, 500, 'Error interno del servidor falso.'); });
    } else estatico(req, res, ruta);
  }, lento);
});
servidor.on('upgrade', (req, sock) => TERM.upgrade(req, sock));
servidor.listen(PUERTO, () => {
  console.log(`Crewdeck (API falsa) en http://localhost:${PUERTO}`);
  if (E.primer_arranque) console.log(`Código de primer arranque: ${CODIGO}`);
  else console.log('Cuenta de prueba: admin / prueba1234' + (opcion('totp') ? ` · TOTP ${TOTP_FIJO}` : ''));
});
