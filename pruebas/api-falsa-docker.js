'use strict';
/*
  Docker falso para la API de pruebas (fase 2: «Contrato de S1» y «Contrato de S2» de PLAN-FASE2.md).
  Mismos formatos que nucleo/src/docker.rs: tamaños y consumos como texto de Docker («312MiB / 7.66GiB»),
  registros «<hora RFC 3339> texto», SSE `linea`, proyectos compose con versiones «AAAAMMDD-HHMMSS-mmm».
  Con --sin-docker todo responde 503 (Docker no disponible).
*/

module.exports = function crearDocker({ json, error, opcion, comp = {} }) {
  const SIN_DOCKER = opcion('sin-docker');
  const ahora = Date.now();
  const iso = (ms) => new Date(ms).toISOString().replace('Z', '000000Z');
  const NUNCA = '0001-01-01T00:00:00Z';
  const hex = (n) => [...Array(n)].map(() => '0123456789abcdef'[Math.floor(Math.random() * 16)]).join('');
  const espera = (ms) => new Promise((r) => setTimeout(r, ms));
  const AGENTE = 'Es un agente de Crewdeck: se gestiona desde Agentes';

  // ---------- imágenes ----------
  const IMG = [
    { id: 'a1b2c3d4e5f6', repositorio: 'crewdeck/agente-claude', etiqueta: 'latest', tamano: '1.21GB', creada: '2 days ago' },
    { id: 'b2c3d4e5f6a7', repositorio: 'ghcr.io/lucas/mooi', etiqueta: '3.4', tamano: '187MB', creada: '5 days ago' },
    { id: 'c3d4e5f6a7b8', repositorio: 'postgres', etiqueta: '16-alpine', tamano: '271MB', creada: '3 weeks ago' },
    { id: 'd4e5f6a7b8c9', repositorio: 'codeberg.org/forgejo/forgejo', etiqueta: '11', tamano: '214MB', creada: '4 weeks ago' },
    { id: 'e5f6a7b8c9d0', repositorio: 'jellyfin/jellyfin', etiqueta: 'latest', tamano: '1.53GB', creada: '2 weeks ago' },
    { id: 'f6a7b8c9d0e1', repositorio: 'ghcr.io/blakeblackshear/frigate', etiqueta: 'stable', tamano: '2.84GB', creada: '6 weeks ago' },
    { id: '0a1b2c3d4e5f', repositorio: 'ollama/ollama', etiqueta: 'latest', tamano: '3.12GB', creada: '2 months ago' },
    { id: '1b2c3d4e5f6a', repositorio: 'alpine', etiqueta: '3.20', tamano: '7.8MB', creada: '5 months ago' },
    { id: '2c3d4e5f6a7b', repositorio: 'nginx', etiqueta: '1.25', tamano: '188MB', creada: '7 months ago' },
    { id: '3d4e5f6a7b8c', repositorio: '<none>', etiqueta: '<none>', tamano: '412MB', creada: '5 days ago', colgada: true },
    { id: '4e5f6a7b8c9d', repositorio: '<none>', etiqueta: '<none>', tamano: '96.5MB', creada: '3 weeks ago', colgada: true },
  ];
  const imagenDe = (ref) => IMG.find((i) => `${i.repositorio}:${i.etiqueta}` === ref || i.repositorio === ref);

  // ---------- contenedores ----------
  const C = [];
  comp.C = C; // la terminal falsa los busca aquí
  const nuevo = (x) => {
    const img = imagenDe(x.imagen);
    const c = {
      id: hex(12), salud: null, iniciado: iso(ahora - 3 * 86400e3), terminado: NUNCA, codigo_salida: 0, reinicios: 0,
      politica_reinicio: 'unless-stopped', proyecto: null, servicio: null, puertos: [], montajes: [], redes: ['bridge'],
      protegido: null, comando: [], variables: ['PATH'], ...x, imagen_id: img ? img.id : hex(12),
    };
    C.push(c);
    return c;
  };
  nuevo({ nombre: 'crewdeck-agente-1', imagen: 'crewdeck/agente-claude:latest', protegido: AGENTE, redes: ['crewdeck'], estado: 'running',
    montajes: [{ tipo: 'volume', nombre: 'crewdeck-agente-1-casa', origen: '/var/lib/docker/volumes/crewdeck-agente-1-casa/_data', destino: '/home/agente', escritura: true }],
    comando: ['crewdeck-agente'], variables: ['PATH', 'CREWDECK_AGENTE', 'HOME'] });
  nuevo({ nombre: 'mooi-web', icono: '/api/tienda/apps/1/mooi/icono', imagen: 'ghcr.io/lucas/mooi:3.4', estado: 'running', salud: 'healthy', proyecto: 'mooi', servicio: 'web', redes: ['mooi_default'],
    puertos: [{ interno: '8080/tcp', ip: '0.0.0.0', publico: '8090' }, { interno: '8080/tcp', ip: '::', publico: '8090' }],
    montajes: [{ tipo: 'bind', nombre: null, origen: '/srv/mooi/subidas', destino: '/app/subidas', escritura: true }],
    comando: ['node', 'servidor.js'], variables: ['PATH', 'NODE_ENV', 'DATABASE_URL', 'MOOI_SECRETO'] });
  nuevo({ nombre: 'mooi-db', imagen: 'postgres:16-alpine', estado: 'running', salud: 'healthy', proyecto: 'mooi', servicio: 'db', redes: ['mooi_default'],
    puertos: [{ interno: '5432/tcp', ip: null, publico: null }],
    montajes: [{ tipo: 'volume', nombre: 'mooi_datos', origen: '/var/lib/docker/volumes/mooi_datos/_data', destino: '/var/lib/postgresql/data', escritura: true }],
    comando: ['postgres'], variables: ['PATH', 'POSTGRES_USER', 'POSTGRES_PASSWORD', 'PGDATA'] });
  nuevo({ nombre: 'frigate', imagen: 'ghcr.io/blakeblackshear/frigate:stable', estado: 'restarting', salud: 'unhealthy', reinicios: 3, codigo_salida: 1, proyecto: 'camaras', servicio: 'frigate',
    terminado: iso(ahora - 40e3), redes: ['camaras_default'], politica_reinicio: 'always',
    puertos: [{ interno: '5000/tcp', ip: '0.0.0.0', publico: '5000' }],
    montajes: [{ tipo: 'bind', nombre: null, origen: '/srv/camaras/config', destino: '/config', escritura: false }, { tipo: 'volume', nombre: 'camaras_grabaciones', origen: '/var/lib/docker/volumes/camaras_grabaciones/_data', destino: '/media/frigate', escritura: true }],
    comando: ['/init'], variables: ['PATH', 'FRIGATE_RTSP_PASSWORD', 'TZ'] });
  nuevo({ nombre: 'forgejo', icono: '/api/docker/contenedores/no-existe/icono', imagen: 'codeberg.org/forgejo/forgejo:11', estado: 'running', salud: null, proyecto: 'forgejo', servicio: 'server', redes: ['forgejo_default'],
    puertos: [{ interno: '3000/tcp', ip: '0.0.0.0', publico: '3300' }, { interno: '22/tcp', ip: '127.0.0.1', publico: '2222' }],
    montajes: [{ tipo: 'bind', nombre: null, origen: '/srv/forgejo', destino: '/data', escritura: true }], variables: ['PATH', 'USER_UID', 'USER_GID'] });
  nuevo({ nombre: 'jellyfin', imagen: 'jellyfin/jellyfin:latest', estado: 'running', salud: 'starting', iniciado: iso(ahora - 20e3),
    puertos: [{ interno: '8096/tcp', ip: '0.0.0.0', publico: '8096' }], redes: ['host'], politica_reinicio: 'always',
    montajes: [{ tipo: 'bind', nombre: null, origen: '/srv/peliculas', destino: '/media', escritura: false }] });
  nuevo({ nombre: 'ollama', imagen: 'ollama/ollama:latest', estado: 'exited', codigo_salida: 0, terminado: iso(ahora - 7200e3), politica_reinicio: 'no',
    puertos: [{ interno: '11434/tcp', ip: null, publico: null }],
    montajes: [{ tipo: 'volume', nombre: 'ollama_modelos', origen: '/var/lib/docker/volumes/ollama_modelos/_data', destino: '/root/.ollama', escritura: true }] });
  nuevo({ nombre: 'pixel-prueba', imagen: 'alpine:3.20', estado: 'paused', politica_reinicio: 'no', comando: ['sleep', 'infinity'] });
  nuevo({ nombre: 'pixel-viejo', imagen: 'nginx:1.25', estado: 'exited', codigo_salida: 137, terminado: iso(ahora - 86400e3), politica_reinicio: 'no' });

  const encendido = (c) => ['running', 'paused', 'restarting'].includes(c.estado);
  const vista = (c) => {
    const { imagen_id, comando, variables, ...v } = c;
    return v;
  };
  const buscar = (id) => C.find((c) => c.id === id || c.nombre === id);

  // ---------- volúmenes y redes ----------
  const VOL = [
    { nombre: 'crewdeck-agente-1-casa', driver: 'local' },
    { nombre: 'mooi_datos', driver: 'local' },
    { nombre: 'camaras_grabaciones', driver: 'local' },
    { nombre: 'ollama_modelos', driver: 'local' },
    { nombre: 'viejo_cache', driver: 'local' },
    { nombre: '8f3a1c9e2b7d4f6a0c5e1b3d7f9a2c4e6b8d0f1a3c5e7b9d2f4a6c8e0b1d3f5a', driver: 'local' },
  ];
  const usadoPor = (n) => C.filter((c) => c.montajes.some((m) => m.nombre === n)).map((c) => c.nombre);
  const RED = [
    { id: hex(12), nombre: 'bridge', driver: 'bridge', alcance: 'local' },
    { id: hex(12), nombre: 'host', driver: 'host', alcance: 'local' },
    { id: hex(12), nombre: 'none', driver: 'null', alcance: 'local' },
    { id: hex(12), nombre: 'crewdeck', driver: 'bridge', alcance: 'local' },
    { id: hex(12), nombre: 'mooi_default', driver: 'bridge', alcance: 'local' },
    { id: hex(12), nombre: 'camaras_default', driver: 'bridge', alcance: 'local' },
    { id: hex(12), nombre: 'forgejo_default', driver: 'bridge', alcance: 'local' },
  ];

  // ---------- registros ----------
  const FRASES = {
    'mooi-web': ['GET /api/plantas 200 12ms', 'GET / 200 3ms', 'POST /api/riegos 201 28ms', 'GET /api/plantas/14 200 9ms', 'GET /salud 200 1ms'],
    'mooi-db': ['LOG:  checkpoint starting: time', 'LOG:  checkpoint complete: wrote 14 buffers (0.1%)', 'LOG:  database system is ready to accept connections'],
    frigate: ['[INFO] Starting Frigate (0.14.1)', '[INFO] Camera processor started for patio', 'ERROR: Unable to read frames from ffmpeg process for patio', 'ERROR: ffmpeg process is not running. exiting capture thread...', '[WARNING] patio: Restarting ffmpeg...'],
    forgejo: ['router: completed GET /api/v1/repos/casa/crewdeck 200 OK in 6.1ms', 'router: completed GET /casa/mooi 200 OK in 18.4ms', 'cron: Finished "update_mirrors"'],
    jellyfin: ['[INF] Startup complete 0:00:18.41', '[INF] Scanning library /media', '[WRN] Unable to find metadata for «Casete.mkv»'],
  };
  const frase = (c, i) => {
    const f = FRASES[c.nombre] || [`${c.nombre}: latido ${i}`, `${c.nombre}: trabajando`, `${c.nombre}: listo`];
    return f[i % f.length];
  };
  const REG = new Map();
  const registrosDe = (c) => {
    if (!REG.has(c.id)) {
      const n = c.nombre === 'pixel-viejo' ? 0 : 320;
      REG.set(c.id, Array.from({ length: n }, (_, i) => `${iso(ahora - (n - i) * 9000)} ${frase(c, i)}`));
    }
    return REG.get(c.id);
  };

  comp.nuevo = (x) => nuevo(x);
  comp.registrosDe = registrosDe; // «pedir revisión» (S2c) los manda a la sala
  // ---------- proyectos compose ----------
  const marca = (ms) => {
    const d = new Date(ms), p = (x, n = 2) => String(x).padStart(n, '0');
    return `${d.getUTCFullYear()}${p(d.getUTCMonth() + 1)}${p(d.getUTCDate())}-${p(d.getUTCHours())}${p(d.getUTCMinutes())}${p(d.getUTCSeconds())}-${p(d.getUTCMilliseconds(), 3)}`;
  };
  const MOOI_1 = `services:\n  web:\n    image: ghcr.io/lucas/mooi:3.3\n    ports:\n      - "8090:8080"\n    environment:\n      NODE_ENV: production\n    depends_on: [db]\n  db:\n    image: postgres:16-alpine\n    volumes:\n      - datos:/var/lib/postgresql/data\nvolumes:\n  datos:\n`;
  const MOOI_2 = MOOI_1.replace('3.3', '3.4').replace('    depends_on: [db]\n', '    depends_on: [db]\n    restart: unless-stopped\n');
  const MOOI = MOOI_2.replace('      NODE_ENV: production\n', '      NODE_ENV: production\n      DATABASE_URL: postgres://mooi@db/mooi\n');
  const CAMARAS = `services:\n  frigate:\n    image: ghcr.io/blakeblackshear/frigate:stable\n    restart: always\n    shm_size: "256mb"\n    ports:\n      - "5000:5000"\n    volumes:\n      - /srv/camaras/config:/config:ro\n      - grabaciones:/media/frigate\nvolumes:\n  grabaciones:\n`;
  const P = new Map([
    ['mooi', { archivo: MOOI, versiones: [{ v: marca(ahora - 86400e3), archivo: MOOI_2 }, { v: marca(ahora - 9 * 86400e3), archivo: MOOI_1 }], anterior: false, actualizaciones: 0 }],
    ['camaras', { archivo: CAMARAS, versiones: [], anterior: false, actualizaciones: 0 }],
  ]);
  comp.P = P; // la tienda falsa instala aquí sus apps
  const NO_GESTIONADOS = [{ nombre: 'forgejo', archivo: '/srv/forgejo/docker-compose.yml' }];
  const deProyecto = (n) => C.filter((c) => c.proyecto === n);
  const estadoCompose = (n) => {
    const cs = deProyecto(n);
    if (!cs.length) return null;
    const cuenta = {};
    for (const c of cs) cuenta[c.estado] = (cuenta[c.estado] || 0) + 1;
    return Object.keys(cuenta).sort().map((k) => `${k}(${cuenta[k]})`).join(', ');
  };
  const nombreValido = (n) => typeof n === 'string' && /^[a-z0-9][a-z0-9_-]{0,62}$/.test(n) && !n.startsWith('crewdeck');
  const validar = (t) => {
    if (typeof t !== 'string' || !t.trim()) return 'El archivo compose no es válido: empty compose file';
    if (t.length > 256 * 1024) return 'grande';
    if (!/^services:\s*$/m.test(t)) return 'El archivo compose no es válido: validating compose.yaml: services must be a mapping';
    if (/\t/.test(t)) return 'El archivo compose no es válido: yaml: found character that cannot start any token';
    return null;
  };
  const servicios = (t) => {
    const v = [];
    let dentro = false, actual = null;
    for (const l of t.split('\n')) {
      if (/^services:/.test(l)) { dentro = true; continue; }
      if (/^\S/.test(l)) dentro = false;
      if (!dentro) continue;
      const s = l.match(/^ {2}([A-Za-z0-9_.-]+):\s*$/);
      if (s) { actual = { servicio: s[1], imagen: 'alpine:3.20' }; v.push(actual); continue; }
      const i = l.match(/^\s+image:\s*["']?([^"'\s]+)/);
      if (i && actual) actual.imagen = i[1];
    }
    return v;
  };
  let cacheLimpia = false;
  const salidaCompose = (n, verbo, cs) => cs.map((c) => ` Container ${c.nombre}  ${verbo}`).join('\n') || ` Network ${n}_default  Created`;

  // ---------- rutas ----------
  return async function docker(req, res, ruta, m, cuerpo, yo) {
    if (ruta !== '/api/docker' && !ruta.startsWith('/api/docker/')) return false;
    const J = (codigo, datos) => (json(res, codigo, datos), true);
    const E = (codigo, msg) => (error(res, codigo, msg), true);
    if (!yo) return E(401, 'Inicia sesión.');
    if (yo.rol !== 'administrador') return E(403, 'Esto solo lo puede hacer un administrador');
    if (SIN_DOCKER) return E(503, 'Docker no está instalado o Crewdeck no puede usarlo');
    const r = ruta.slice('/api/docker'.length).split('/').filter(Boolean).map(decodeURIComponent);
    const rm = `${m} ${r[0] || ''}`;

    if (rm === 'GET contenedores' && r.length === 1) return J(200, C.map(vista).sort((a, b) => ((a.proyecto || '~') + a.nombre).localeCompare((b.proyecto || '~') + b.nombre)));
    if (rm === 'GET estadisticas') {
      await espera(400);
      return J(200, C.filter((c) => c.estado === 'running').map((c, i) => {
        const cpu = c.nombre === 'jellyfin' ? 38 + Math.random() * 20 : c.nombre === 'mooi-web' ? 2 + Math.random() * 4 : Math.random() * 3;
        const mem = { 'crewdeck-agente-1': 412, 'mooi-web': 168, 'mooi-db': 96, forgejo: 231, jellyfin: 1342 }[c.nombre] || 40;
        return { id: c.id, nombre: c.nombre, cpu: Math.round(cpu * 100) / 100, memoria_pct: Math.round((mem / 7843) * 10000) / 100,
          memoria: `${(mem + Math.random() * 4).toFixed(1)}MiB / 7.66GiB`, red: `${(1.2 + i).toFixed(1)}MB / ${(640 + i * 90)}kB`, disco: `${12 + i * 3}MB / ${4 + i}MB`, procesos: String(8 + i * 3) };
      }));
    }
    if (r[0] === 'contenedores' && r[1]) {
      const c = buscar(r[1]);
      if (!c) return E(404, 'Ese contenedor no existe');
      // «Dar acceso a los agentes» (2026-12-24): por puerto publicado, qué agentes entran por la salida.
      if (r[2] === 'agentes' && r.length === 3) {
        if (String(c.nombre).startsWith('crewdeck-')) return E(403, 'Es de Crewdeck: no se abre a los agentes desde aquí');
        const puertos = [...new Set((c.puertos || []).filter((p) => p.publico && String(p.interno).endsWith('/tcp')).map((p) => Number(p.publico)))];
        c.accesos = c.accesos || {};
        const ags = (globalThis.AGENTES_FALSOS || []).filter((a) => a.tipo !== 'ollama');
        if (m === 'PUT') {
          const b = cuerpo || {};
          if (!puertos.includes(b.puerto)) return E(400, 'Ese puerto no lo publica este contenedor');
          c.accesos[b.puerto] = { agentes: (b.agentes || []).filter((x) => ags.some((a) => a.id === x)), nota: String(b.nota || '').slice(0, 200) };
        } else if (m !== 'GET') return E(405, 'Método no permitido');
        const notas = Object.fromEntries(Object.entries(c.accesos).map(([p, v]) => [p, v.nota]));
        return J(200, { contenedor: c.nombre, puertos, ip: '192.168.0.10', notas,
          agentes: ags.map((a) => ({ id: a.id, nombre: a.nombre, puertos: puertos.filter((p) => ((c.accesos[p] || {}).agentes || []).includes(a.id)), internet_libre: false })) });
      }
      if (m === 'GET' && r.length === 2) return J(200, { ...vista(c), comando: c.comando, variables: c.variables });
      if (m === 'GET' && r[2] === 'registros' && r.length === 3) {
        const n = Math.min(5000, Math.max(1, Number(new URL(req.url, 'http://x').searchParams.get('lineas')) || 200));
        return J(200, { lineas: registrosDe(c).slice(-n) });
      }
      if (m === 'GET' && r[2] === 'registros' && r[3] === 'vivo') {
        res.writeHead(200, { 'Content-Type': 'text/event-stream', 'Cache-Control': 'no-cache', Connection: 'keep-alive', 'X-Accel-Buffering': 'no' });
        res.write(': listo\n\n');
        let i = registrosDe(c).length;
        const t = setInterval(() => {
          if (!['running', 'restarting'].includes(c.estado)) return;
          const l = `${iso(Date.now())} ${frase(c, i++)}`;
          registrosDe(c).push(l);
          res.write(`event: linea\ndata: ${l}\n\n`);
        }, 900);
        const latido = setInterval(() => res.write(': latido\n\n'), 15000);
        req.on('close', () => { clearInterval(t); clearInterval(latido); });
        return true;
      }
      if (m === 'POST' && r.length === 3) {
        const a = r[2];
        if (!['iniciar', 'detener', 'reiniciar', 'pausar', 'reanudar'].includes(a)) return E(404, 'Acción no válida');
        if (c.protegido) return E(403, c.protegido);
        await espera(500);
        if (a === 'pausar' && c.estado !== 'running') return E(409, `Error response from daemon: container ${c.id} is not running`);
        if (a === 'reanudar' && c.estado !== 'paused') return E(409, `Error response from daemon: container ${c.id} is not paused`);
        if (a === 'iniciar' && c.estado === 'paused') return E(409, `Error response from daemon: cannot start a paused container, try unpause instead`);
        if (a === 'detener') Object.assign(c, { estado: 'exited', codigo_salida: 0, terminado: iso(Date.now()), salud: null });
        if (a === 'iniciar' || a === 'reiniciar' || a === 'reanudar') {
          if (a !== 'reanudar') Object.assign(c, { iniciado: iso(Date.now()), salud: c.salud === null ? null : 'starting' });
          c.estado = c.nombre === 'frigate' ? 'restarting' : 'running';
        }
        if (a === 'pausar') c.estado = 'paused';
        return J(200, vista(c));
      }
      if (m === 'DELETE' && r.length === 2) {
        if (c.protegido) return E(403, c.protegido);
        if (encendido(c)) return E(409, 'Detén el contenedor antes de borrarlo');
        C.splice(C.indexOf(c), 1);
        return J(200, { ok: true });
      }
      return E(404, 'No existe.');
    }

    if (rm === 'GET imagenes') {
      const usadas = new Set(C.map((c) => c.imagen_id));
      return J(200, IMG.map(({ colgada, ...i }) => ({ ...i, en_uso: usadas.has(i.id), de_crewdeck: i.repositorio.startsWith('crewdeck/') })));
    }
    if (rm === 'DELETE imagenes' && r[1]) {
      const i = IMG.find((x) => x.id === r[1] || `${x.repositorio}:${x.etiqueta}` === r[1]);
      if (!i) return E(404, 'Esa imagen no existe');
      if (i.repositorio.startsWith('crewdeck/')) return E(403, 'Es una imagen de los agentes de Crewdeck');
      if (C.some((c) => c.imagen_id === i.id)) return E(409, 'La usa algún contenedor: bórralo antes');
      IMG.splice(IMG.indexOf(i), 1);
      return J(200, { ok: true });
    }
    if (rm === 'GET volumenes') return J(200, VOL.map((v) => ({ ...v, usado_por: usadoPor(v.nombre), protegido: v.nombre.startsWith('crewdeck-agente-') })));
    if (rm === 'DELETE volumenes' && r[1]) {
      const v = VOL.find((x) => x.nombre === r[1]);
      if (v && v.nombre.startsWith('crewdeck-agente-')) return E(403, 'Es el volumen de un agente: se borra al borrar el agente');
      if (!v) return E(409, `Error response from daemon: get ${r[1]}: no such volume`);
      const u = usadoPor(v.nombre);
      if (u.length) return E(409, `Lo usa: ${u.join(', ')}`);
      VOL.splice(VOL.indexOf(v), 1);
      return J(200, { ok: true });
    }
    if (rm === 'GET redes') return J(200, RED);
    if (rm === 'POST limpiar') {
      await espera(700);
      const usadas = new Set(C.map((c) => c.imagen_id));
      const fuera = IMG.filter((i) => i.colgada && !usadas.has(i.id));
      const mb = fuera.reduce((s, i) => s + parseFloat(i.tamano), 0);
      for (const i of fuera) IMG.splice(IMG.indexOf(i), 1);
      const cache = cacheLimpia ? '0B' : '1.34GB';
      cacheLimpia = true;
      return J(200, { imagenes: mb ? `${mb.toFixed(1)}MB` : '0B', cache });
    }

    // proyectos
    if (rm === 'GET proyectos' && r.length === 1) {
      const v = [...P.entries()].map(([n, p]) => ({ nombre: n, gestionado: true, estado: estadoCompose(n) || 'sin crear', versiones: p.versiones.length }));
      for (const x of NO_GESTIONADOS) v.push({ nombre: x.nombre, gestionado: false, estado: estadoCompose(x.nombre) || 'exited(1)', archivo: x.archivo });
      return J(200, v.sort((a, b) => a.nombre.localeCompare(b.nombre)));
    }
    if (rm === 'POST proyectos' && r.length === 1) {
      const n = typeof cuerpo.nombre === 'string' ? cuerpo.nombre.trim() : '';
      if (!nombreValido(n)) return E(400, 'Nombre no válido: minúsculas, números, - y _ (máx. 63), sin empezar por «crewdeck»');
      if (P.has(n) || NO_GESTIONADOS.some((x) => x.nombre === n)) return E(409, 'Ya existe un proyecto con ese nombre');
      const mal = validar(cuerpo.archivo);
      if (mal === 'grande') return E(413, 'El archivo compose es demasiado grande');
      if (mal) return E(400, mal);
      P.set(n, { archivo: cuerpo.archivo, versiones: [], anterior: false, actualizaciones: 0 });
      return J(201, { nombre: n });
    }
    if (r[0] === 'proyectos' && r[1]) {
      const n = r[1];
      if (!nombreValido(n)) return E(400, 'Nombre de proyecto no válido');
      const p = P.get(n);
      if (!p) return E(404, 'Ese proyecto no lo gestiona Crewdeck');
      if (m === 'GET' && r.length === 2) return J(200, { nombre: n, archivo: p.archivo, versiones: p.versiones.map((x) => x.v), contenedores: deProyecto(n).map(vista), puede_volver: p.anterior });
      if (m === 'PUT' && r.length === 2) {
        if (cuerpo.archivo === p.archivo) return J(200, { ok: true, sin_cambios: true });
        const mal = validar(cuerpo.archivo);
        if (mal === 'grande') return E(413, 'El archivo compose es demasiado grande');
        if (mal) return E(400, mal);
        p.versiones.unshift({ v: marca(Date.now()), archivo: p.archivo });
        p.versiones = p.versiones.slice(0, 30);
        p.archivo = cuerpo.archivo;
        return J(200, { ok: true, versiones: p.versiones.map((x) => x.v) });
      }
      if (m === 'GET' && r[2] === 'versiones' && r[3]) {
        const v = p.versiones.find((x) => x.v === r[3]);
        return v ? J(200, { version: v.v, archivo: v.archivo }) : E(404, 'Esa versión no existe');
      }
      if (m === 'POST' && r.length === 3) {
        const a = r[2];
        if (a === 'aplicar') {
          await espera(1500);
          const quiere = servicios(p.archivo);
          const antes = deProyecto(n);
          for (const c of antes) if (!quiere.some((s) => s.servicio === c.servicio)) C.splice(C.indexOf(c), 1);
          const lineas = [];
          for (const s of quiere) {
            let c = deProyecto(n).find((x) => x.servicio === s.servicio);
            if (!c) { c = nuevo({ nombre: `${n}-${s.servicio}-1`, imagen: s.imagen, estado: 'running', proyecto: n, servicio: s.servicio, redes: [`${n}_default`] }); lineas.push(` Container ${c.nombre}  Created`); }
            else if (c.imagen !== s.imagen) { c.imagen = s.imagen; lineas.push(` Container ${c.nombre}  Recreated`); }
            if (c.nombre !== 'frigate') c.estado = 'running';
            lineas.push(` Container ${c.nombre}  Started`);
          }
          return J(200, { ok: true, salida: lineas.join('\n') });
        }
        if (a === 'detener') {
          await espera(600);
          const cs = deProyecto(n);
          for (const c of cs) Object.assign(c, { estado: 'exited', codigo_salida: 0, terminado: iso(Date.now()) });
          return J(200, { ok: true, salida: salidaCompose(n, 'Stopped', cs) });
        }
        if (a === 'reiniciar') {
          await espera(600);
          const cs = deProyecto(n);
          for (const c of cs) Object.assign(c, { estado: c.nombre === 'frigate' ? 'restarting' : 'running', iniciado: iso(Date.now()) });
          return J(200, { ok: true, salida: salidaCompose(n, 'Started', cs) });
        }
        if (a === 'actualizar') {
          const cs = deProyecto(n);
          if (!cs.length) return E(409, 'El proyecto no tiene contenedores: aplícalo primero');
          await espera(1500);
          p.anterior = true;
          const actualizados = p.actualizaciones++ === 0 && cs.some((c) => c.servicio === 'web') ? ['web'] : [];
          const salida = cs.map((c) => ` ${c.servicio} Pulled`).join('\n') + '\n' + salidaCompose(n, actualizados.length ? 'Recreated' : 'Running', cs);
          return J(200, { ok: true, actualizados, salida });
        }
        if (a === 'volver') {
          if (!p.anterior) return E(404, 'No hay una actualización anterior a la que volver');
          await espera(800);
          p.anterior = false; // no se vuelve dos veces a lo mismo (S5b)
          let compose_restaurado = false;
          if (p.compose_previo) { p.versiones.unshift({ v: marca(Date.now()), archivo: p.archivo }); p.archivo = p.compose_previo; delete p.compose_previo; compose_restaurado = true; if (comp.alVolver) comp.alVolver(n); }
          return J(200, { ok: true, compose_restaurado, salida: salidaCompose(n, 'Recreated', deProyecto(n)) + '\n' + salidaCompose(n, 'Started', deProyecto(n)) });
        }
        return E(404, 'Acción no válida');
      }
      if (m === 'DELETE' && r.length === 2) {
        await espera(600);
        for (const c of deProyecto(n)) C.splice(C.indexOf(c), 1);
        P.delete(n);
        return J(200, { ok: true });
      }
    }
    return E(404, 'No existe.');
  };
};
