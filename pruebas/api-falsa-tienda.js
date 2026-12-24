'use strict';
/*
  Tienda de apps falsa («Contrato de S5a» y «Contrato de S5b» de PLAN-FASE2.md). Todo en memoria. Solo administradores.
  - Ninguna tienda viene agregada. Con --tienda ya está la de CasaOS y Jellyfin instalada (con actualización).
  - Agregar: solo https:// sin usuario; 428 sin «entiendo»; 409 si ya está; una URL con «falla» da 502.
  - «Actualizar tienda» trae versiones nuevas de Jellyfin, Excalidraw y Uptime Kuma (esta pide Docker: 428 al actualizar).
  - Instalar crea un proyecto compose en el Docker falso (tarda ~2,5 s). La app «Rota» da 502 (se crea, no arranca).
  - Volver a la versión anterior (Docker > proyecto > volver) devuelve también la versión de la tienda.
  S5c: con --oficial el equipo tiene tienda oficial y viene agregada (va primero). Quitarla la deja quitada
  (oficial_quitada) y POST /api/tienda/oficial la vuelve a poner. GET /api/tienda/actualizaciones lista las
  apps instaladas con versión nueva (con --tienda: Jellyfin).
*/
module.exports = function crearTienda({ json, error, opcion, docker }) {
  const ahora = () => Math.floor(Date.now() / 1000);
  const espera = (ms) => new Promise((r) => setTimeout(r, ms));
  const AVISO = 'Las apps de tiendas externas no las revisa Crewdeck. Antes de instalar, mira qué permisos pide cada una.';
  const PROHIBIDAS = ['/', '/etc', '/usr', '/bin', '/sbin', '/lib', '/boot', '/proc', '/sys', '/dev', '/root', '/var/lib/crewdeck'];
  const BASES = [{ ruta: '/srv/datos', nombre: 'Disco «datos»' }, { ruta: '/srv/crewdeck', nombre: 'Disco del sistema (/srv/crewdeck)' }];

  // Catálogo de la tienda de CasaOS (resumido). p: puertos [publicado, interno, descripción]; v: carpetas [origen, destino];
  // r: riesgos; web: puerto del equipo de la página principal (port_map).
  const P = (pub, int, d, proto = 'tcp') => ({ publicado: pub, interno: int, descripcion: d, proto });
  const CATALOGO = [
    { app: 'Jellyfin', titulo: 'Jellyfin', lema: 'Tu cine en casa: películas, series y música', categoria: 'Media', autor: 'Jellyfin', color: '#7a5cd6', destacada: true,
      descripcion: 'Servidor de medios libre. Organiza tus películas, series y música y míralas desde cualquier dispositivo.',
      consejos: 'Pon tus películas en la carpeta de medios antes de abrirlo: así las encuentra en el primer escaneo.',
      imagenes: ['jellyfin/jellyfin:10.10'], p: [P('8096', '8096', 'Página web')], v: [['/DATA/AppData/$AppID/config', '/config'], ['/DATA/Media', '/media']], web: { puerto: '8096', ruta: '/', esquema: 'http' } },
    { app: 'Excalidraw', titulo: 'Excalidraw', lema: 'Pizarra para dibujar diagramas a mano alzada', categoria: 'Utilities', autor: 'Excalidraw', color: '#6965db', destacada: true,
      descripcion: 'Pizarra virtual para bocetos y diagramas con aspecto de dibujo a mano. Todo se guarda en tu navegador.',
      imagenes: ['excalidraw/excalidraw:latest'], p: [P('8095', '80', 'Página web')], v: [], web: { puerto: '8095', ruta: '/', esquema: 'http' } },
    { app: 'HomeAssistant', titulo: 'Home Assistant', lema: 'Domótica de tu casa, sin la nube', categoria: 'Home Automation', autor: 'Home Assistant', color: '#2f74c9', destacada: true,
      descripcion: 'Controla luces, enchufes, sensores y cámaras de tu casa desde un solo lugar, con automatizaciones.',
      consejos: 'Usa la red del equipo para encontrar los dispositivos de tu casa. Puede tardar un par de minutos en arrancar la primera vez.',
      imagenes: ['ghcr.io/home-assistant/home-assistant:stable'], p: [], v: [['/DATA/AppData/$AppID/config', '/config'], ['/run/dbus', '/run/dbus']],
      r: [['red_equipo', 'Usa la red del equipo directamente (todos sus puertos)'], ['privileged', 'Acceso total al equipo (modo privilegiado)'], ['carpeta', 'Ve una carpeta del equipo: /run/dbus']],
      web: { puerto: '8123', ruta: '/', esquema: 'http' } },
    { app: 'Nextcloud', titulo: 'Nextcloud', lema: 'Tu nube de archivos, calendario y contactos', categoria: 'Cloud', autor: 'Nextcloud', color: '#3b6fd1',
      descripcion: 'Guarda y sincroniza archivos, fotos, calendario y contactos en tu propio servidor.',
      imagenes: ['nextcloud:30'], p: [P('10081', '80', 'Página web')], v: [['/DATA/AppData/$AppID/html', '/var/www/html']], web: { puerto: '10081', ruta: '/', esquema: 'http' } },
    { app: 'Immich', titulo: 'Immich', lema: 'Respaldo de fotos y videos del celular', categoria: 'Gallery', autor: 'Immich', color: '#2f9c86',
      descripcion: 'Respaldo automático de fotos y videos con búsqueda por caras, lugares y objetos.',
      imagenes: ['ghcr.io/immich-app/immich-server:release', 'redis:7-alpine', 'tensorchord/pgvecto-rs:pg16'], p: [P('2283', '2283', 'Página web')],
      v: [['/DATA/AppData/$AppID/upload', '/usr/src/app/upload'], ['/DATA/AppData/$AppID/pgdata', '/var/lib/postgresql/data']], web: { puerto: '2283', ruta: '/', esquema: 'http' } },
    { app: 'Vaultwarden', titulo: 'Vaultwarden', lema: 'Gestor de contraseñas compatible con Bitwarden', categoria: 'Utilities', autor: 'dani-garcia', color: '#4f5768',
      descripcion: 'Servidor ligero compatible con las apps de Bitwarden para guardar tus contraseñas.',
      consejos: 'Las apps de Bitwarden piden https: ponlo detrás de un proxy con certificado.',
      imagenes: ['vaultwarden/server:latest'], p: [P('8097', '80', 'Página web')], v: [['/DATA/AppData/$AppID/data', '/data']], web: { puerto: '8097', ruta: '/', esquema: 'http' } },
    { app: 'UptimeKuma', titulo: 'Uptime Kuma', lema: 'Avisa si tus webs se caen', categoria: 'Network', autor: 'louislam', color: '#4a9a45',
      descripcion: 'Vigila tus webs y servicios y te avisa por Telegram, correo y más cuando algo deja de responder.',
      imagenes: ['louislam/uptime-kuma:1'], p: [P('3001', '3001', 'Página web')], v: [['/DATA/AppData/$AppID/data', '/app/data']], web: { puerto: '3001', ruta: '/', esquema: 'http' } },
    { app: 'Dashy', titulo: 'Dashy', lema: 'Página de inicio con todos tus servicios', categoria: 'Utilities', autor: 'Lissy93', color: '#d9822b', icono: false,
      descripcion: 'Un tablero con accesos a tus servicios, con estado en vivo y temas.',
      imagenes: ['lissy93/dashy:latest'], p: [P('8080', '8080', 'Página web')], v: [['/DATA/AppData/$AppID/conf.yml', '/app/user-data/conf.yml']], web: { puerto: '8080', ruta: '/', esquema: 'http' } },
    { app: 'qBittorrent', titulo: 'qBittorrent', lema: 'Descargas por torrent con página web', categoria: 'Downloader', autor: 'linuxserver.io', color: '#3d8fd1',
      descripcion: 'Cliente de torrents con interfaz web.',
      consejos: 'El usuario es admin y la contraseña temporal aparece en los registros del contenedor la primera vez.',
      imagenes: ['linuxserver/qbittorrent:latest'], p: [P('8181', '8080', 'Página web'), P('6881', '6881', 'Conexiones de torrent'), P('6881', '6881', 'Conexiones de torrent', 'udp')],
      v: [['/DATA/AppData/$AppID/config', '/config'], ['/DATA/Downloads', '/downloads']], web: { puerto: '8181', ruta: '/', esquema: 'http' } },
    { app: 'Portainer', titulo: 'Portainer', lema: 'Otro panel para administrar Docker', categoria: 'Developer', autor: 'Portainer', color: '#13bef9',
      descripcion: 'Panel web para administrar contenedores, imágenes y redes de Docker.',
      imagenes: ['portainer/portainer-ce:latest'], p: [P('9443', '9443', 'Página web (https)')], v: [['/var/run/docker.sock', '/var/run/docker.sock'], ['/DATA/AppData/$AppID/data', '/data']],
      r: [['docker', 'Controla Docker (equivale a control total del equipo)']], web: { puerto: '9443', ruta: '/', esquema: 'https' } },
    { app: 'Code-Server', titulo: 'Code Server', lema: 'VS Code en el navegador', categoria: 'Developer', autor: 'coder', color: '#1f6fb5', icono: false,
      descripcion: 'El editor VS Code en una página web, con terminal y extensiones.',
      imagenes: ['linuxserver/code-server:latest'], p: [P('8443', '8443', 'Página web')], v: [['/DATA/AppData/$AppID/config', '/config']], web: { puerto: '8443', ruta: '/', esquema: 'http' } },
    { app: 'PiKVM', titulo: 'PiKVM', lema: 'Control remoto de otro equipo por hardware', categoria: 'Network', autor: 'pikvm', color: '#6d7a88', arquitecturas: ['arm64', 'arm'],
      descripcion: 'Solo funciona en placas Raspberry Pi con el hardware de PiKVM.',
      imagenes: ['pikvm/kvmd:latest'], p: [P('8443', '443', 'Página web')], v: [], web: { puerto: '8443', ruta: '/', esquema: 'https' } },
    { app: 'Rota', titulo: 'App que no arranca', lema: 'Para probar el error al instalar', categoria: 'Developer', autor: 'pruebas', color: '#a33', icono: false,
      descripcion: 'Se crea su proyecto pero el contenedor no arranca.', imagenes: ['ejemplo/rota:1'], p: [P('8099', '80', 'Página web')], v: [], web: { puerto: '8099', ruta: '/', esquema: 'http' } },
    // §5.34 fase 3: se construye desde su código (x-crewdeck.fuente), sin imagen hecha.
    { app: 'Whoami', titulo: 'Whoami', lema: 'Responde con los datos de cada petición', categoria: 'Developer', autor: 'traefik', color: '#2b7a9b',
      descripcion: 'Servidor web mínimo que devuelve la información de la petición. Útil para probar proxies.', imagenes: [], p: [P('8097', '80', 'Página web')], v: [], web: { puerto: '8097', ruta: '/', esquema: 'http' },
      fuente: { repo: 'https://github.com/traefik/whoami', commit: '7e1f0b4ad9c2e35f6a8b0c1d2e3f405162738495', version: 'v1.11.0', carpeta: '' }, r: [['build', 'Construye su imagen desde código (./codigo), en vez de bajarla hecha']] },
  ];
  // Lo que cambia al pulsar «Actualizar tienda» (versión 2 de la app).
  const NUEVAS = {
    Jellyfin: { imagenes: ['jellyfin/jellyfin:10.11'] },
    Excalidraw: { imagenes: ['excalidraw/excalidraw:v0.18'] },
    UptimeKuma: { imagenes: ['louislam/uptime-kuma:2'], v: [['/DATA/AppData/$AppID/data', '/app/data'], ['/var/run/docker.sock', '/var/run/docker.sock']],
      r: [['docker', 'Controla Docker (equivale a control total del equipo)']] },
  };

  const OFICIAL = opcion('oficial') ? 'https://github.com/AxelFMoreno/crewdeck-apps' : '';
  const CADA_HORAS = 12;
  const CLAVE_A = 'RWRsfXYt6yCLXNwYM6ACHeBqRiXm9LO5i+4ZXNoBQjTVA657sTnTV4oR', CLAVE_B = 'RWSdu5s5e1/RSnx1d0ruTJqIzzGZ2ILHVOWlWIO7cnxtvrklVM7ArBNv';
  const T = { tiendas: [], sig: 1, version: new Map(), inst: new Map(), oficialQuitada: false }; // inst: "tid/app" → { proyecto, version, previa }
  const llave = (tid, app) => `${tid}/${app}`;
  const datosApp = (tid, a) => ({ ...a, ...((T.version.get(llave(tid, a.app)) || 1) > 1 ? NUEVAS[a.app] || {} : {}) });
  const arquitectura = 'amd64';
  const compatible = (a) => !a.arquitecturas || a.arquitecturas.includes(arquitectura);
  const instalacion = (tid, app) => {
    const i = T.inst.get(llave(tid, app));
    if (i && !docker.P.has(i.proyecto)) { T.inst.delete(llave(tid, app)); return null; } // se quitó desde Docker
    return i || null;
  };
  const ocupados = () => {
    const s = new Set([22, 139, 445, 8080]);
    for (const c of docker.C) for (const p of c.puertos || []) if (p.publico) s.add(Number(p.publico));
    return s;
  };
  const riesgosDe = (a) => (a.r || []).map(([tipo, texto]) => ({ servicio: a.app.toLowerCase(), tipo, texto }));
  const resumen = (tid, a0) => {
    const a = datosApp(tid, a0), i = instalacion(tid, a.app);
    return { tienda: tid, app: a.app, id: a.app.toLowerCase(), titulo: a.titulo, lema: a.lema, categoria: a.categoria, autor: a.autor,
      arquitecturas: a.arquitecturas || ['amd64', 'arm64'], icono: a.icono !== false, compatible: compatible(a),
      instalada: i ? i.proyecto : null, actualizacion: !!i && i.version !== (T.version.get(llave(tid, a.app)) || 1), destacada: !!a.destacada, codigo: !!a.fuente };
  };
  const detalle = (tid, a0) => {
    const a = datosApp(tid, a0), oc = ocupados(), sv = a.app.toLowerCase();
    return { ...resumen(tid, a0), descripcion: a.descripcion, consejos: a.consejos || null, proyecto: sv, imagenes: a.imagenes,
      puertos: a.p.map((p) => ({ servicio: sv, interno: p.interno, publicado: p.publicado, proto: p.proto, descripcion: p.descripcion, ocupado: oc.has(Number(p.publicado)) })),
      carpetas: a.v.map(([o, d]) => ({ servicio: sv, origen: o, destino: d, de_datos: o.startsWith('/DATA'), del_equipo: o.startsWith('/'), descripcion: null })),
      variables: [{ servicio: sv, nombre: 'TZ', valor: '$TZ', descripcion: 'Zona horaria' }], riesgos: riesgosDe(a), bases_sugeridas: BASES.map((b) => ({ ...b })), web: { ...a.web },
      fuente: a.fuente || null, firma: (T.tiendas.find((x) => x.id === tid) || {}).firma || null };
  };
  const baseValida = (b) => {
    if (typeof b !== 'string' || !b.startsWith('/') || b.length > 200 || /[$:"\x00-\x1f]/.test(b) || /(^|\/)\.\.?(\/|$)/.test(b)) return false;
    const limpia = b.replace(/\/+$/, '') || '/';
    return !PROHIBIDAS.some((x) => limpia === x || (x !== '/' && b.startsWith(x + '/')));
  };
  const compose = (a, proyecto, base, puertos) => {
    const sv = a.app.toLowerCase();
    let t = `name: ${proyecto}\nservices:\n  ${sv}:\n    image: ${a.imagenes[0]}\n    restart: unless-stopped\n`;
    if (a.p.length) t += '    ports:\n' + a.p.map((p) => `      - "${puertos[p.interno] || p.publicado}:${p.interno}/${p.proto}"\n`).join('');
    if (a.v.length) t += '    volumes:\n' + a.v.map(([o, d]) => `      - ${o.replace('/DATA', base.replace(/\/+$/, '')).replace('$AppID', proyecto)}:${d}\n`).join('');
    return t;
  };
  const crearProyecto = (a, proyecto, base, puertos, estado) => {
    docker.P.set(proyecto, { archivo: compose(a, proyecto, base, puertos), versiones: [], anterior: false, actualizaciones: 0 });
    docker.nuevo({ nombre: `${proyecto}-${a.app.toLowerCase()}-1`, imagen: a.imagenes[0], estado, codigo_salida: estado === 'running' ? 0 : 1, proyecto, servicio: a.app.toLowerCase(),
      redes: [`${proyecto}_default`], puertos: a.p.filter((p) => p.proto === 'tcp').map((p) => ({ interno: `${p.interno}/tcp`, ip: '0.0.0.0', publico: String(puertos[p.interno] || p.publicado) })) });
  };
  const avisosDe = (a) => a.v.filter(([o]) => o.startsWith('/') && !o.startsWith('/DATA') && o !== '/var/run/docker.sock' && o !== '/run/dbus').map(([o]) => `Se omitió la carpeta ${o} (no existe en este equipo)`)
    .concat(a.app === 'HomeAssistant' ? ['Se omitió el dispositivo /dev/ttyACM0 (no existe en este equipo)'] : []);
  const agregar = (url) => {
    const t = { id: T.sig++, nombre: url.replace(/\/+$/, '').replace(/\.git$/, '').split('/').slice(-2).join('/'), url, actualizada: ahora(), apps: CATALOGO.length, error: null, creada: ahora(), oficial: !!OFICIAL && url === OFICIAL };
    // Firma (auditoría 2026-12): la oficial firmada; una dirección con «firmada», clave por aceptar; las demás sin firma.
    if (t.oficial) Object.assign(t, { firma: 'firmada', clave: CLAVE_A, clave_id: '5C8B20EB2D767D6C' });
    else if (/firmada/.test(url)) Object.assign(t, { firma: 'por_confirmar', apps: 0, clave: null, clave_id: null, clave_nueva: CLAVE_B, clave_nueva_id: '4AD15F7B399BBB9D' });
    else t.firma = 'sin_firma';
    T.tiendas.push(t);
    return t;
  };
  // Las tiendas de ejemplo para las capturas.
  if (OFICIAL) agregar(OFICIAL).actualizada = ahora() - 40 * 60;
  if (opcion('tienda')) {
    const t = agregar('https://github.com/IceWhaleTech/CasaOS-AppStore');
    t.actualizada = ahora() - 3 * 3600;
    const a = CATALOGO[0];
    crearProyecto(a, 'jellyfin', '/srv/datos', {}, 'running');
    T.inst.set(llave(t.id, a.app), { proyecto: 'jellyfin', version: 1, previa: null });
    T.version.set(llave(t.id, a.app), 2);
  }
  // Apps desde su código (§5.34, fase 2): «whoami» en v1.10.3 con la v1.11.0 publicada.
  T.codApps = [];
  if (opcion('tienda')) {
    const C1 = '1a2b3c4d5e6f708192a3b4c5d6e7f80910111213', C2 = '9f8e7d6c5b4a39281706f5e4d3c2b1a0ffeeddcc';
    T.codApps.push({ proyecto: 'whoami', repo: 'https://github.com/traefik/whoami', referencia: 'v1.10.3', commit: C1, licencia: 'Apache-2.0', construido: ahora() - 86400, nueva: { referencia: 'v1.11.0', commit: C2, visto: ahora() - 3600 }, anterior: null });
    docker.P.set('whoami', { archivo: 'name: whoami\nservices:\n  app:\n    image: crewdeck-codigo/traefik-whoami:1a2b3c4d5e6f\n    build:\n      context: ./codigo\n', versiones: [], anterior: false, actualizaciones: 0 });
    docker.nuevo({ nombre: 'whoami-app-1', imagen: 'crewdeck-codigo/traefik-whoami:1a2b3c4d5e6f', estado: 'running', codigo_salida: 0, proyecto: 'whoami', servicio: 'app', redes: ['whoami_default'], puertos: [] });
  }
  T.eqApps = [];
  if (opcion('tienda')) {
    T.eqApps.push({ equipo: 1, equipo_nombre: 'nas-casa', proyecto: 'web-equipo', tipo: 'tienda', tienda: 1, app: 'Web', titulo: 'Web en equipo', instalada: ahora() - 7200, por: 'admin', nueva: true, anterior: null });
    T.eqApps.push({ equipo: 1, equipo_nombre: 'nas-casa', proyecto: 'whoami', tipo: 'codigo', repo: 'https://github.com/traefik/whoami', referencia: 'v1.10.3', commit: '1a2b3c4d5e6f708192a3b4c5d6e7f80910111213', licencia: 'Apache-2.0', instalada: ahora() - 3600, por: 'admin', nueva: { referencia: 'v1.11.0', commit: '9f8e7d6c5b4a39281706f5e4d3c2b1a0ffeeddcc', visto: ahora() - 600 }, sin_origen: false, anterior: null });
  }
  // Volver a la versión anterior desde Docker: también la de la tienda (y la de una app desde su código).
  docker.alVolver = (n) => {
    for (const i of T.inst.values()) if (i.proyecto === n && i.previa) { i.version = i.previa; i.previa = null; }
    const c = T.codApps.find((x) => x.proyecto === n);
    if (c && c.anterior) { Object.assign(c, c.anterior); c.anterior = null; c.nueva = null; }
  };

  const icono = (a) => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="16" fill="${a.color}"/><text x="32" y="43" font-family="sans-serif" font-size="30" font-weight="700" text-anchor="middle" fill="#fff">${a.titulo[0]}</text></svg>`;

  return async function apiTienda(req, res, ruta, m, b, yo) {
    if (!ruta.startsWith('/api/tienda/')) return false;
    const J = (c, d) => (json(res, c, d), true);
    const E = (c, msg, extra) => (error(res, c, msg, extra), true);
    if (!yo) return E(401, 'Inicia sesión.');
    if (yo.rol !== 'administrador') return E(403, 'Esto solo lo puede hacer un administrador');
    const r = ruta.slice('/api/tienda/'.length).split('/').map(decodeURIComponent);
    const tiendaDe = (id) => T.tiendas.find((t) => String(t.id) === String(id));

    // «Desde GitHub o Forgejo» (§5.34): «sin-licencia» en la dirección da un repo sin licencia y con textos para una IA.
    if (r[0] === 'codigo' && m === 'POST' && r[1] === 'analizar') {
      const url = String(b.url || '').trim();
      if (!/^(https?:\/\/[^/@\s]+|github\.com)\/[\w.-]+\/[\w.-]+/.test(url)) return E(400, 'Pega la dirección del repositorio (https://github.com/dueño/repo o la de un Forgejo)');
      await espera(900);
      const repo = url.replace(/^https?:\/\//, '').replace(/^github\.com/, 'https://github.com').replace(/^(?!https?:)/, 'https://');
      const malo = /sin-licencia/.test(url), nombre = url.split('/')[4] || 'app';
      T.codigo = { id: 'a' + Date.now(), malo, nombre };
      return J(200, {
        analisis: T.codigo.id, repo, referencia: b.referencia || 'v1.4.0', commit: '1ce75d01b697a1f0c2e3d4b5a6978877665544aa', forma: malo ? 'compose' : 'dockerfile', archivos: 42,
        estado: 'compatible', licencia: malo ? null : 'MIT', licencia_limita: false, proyecto: nombre, arquitectura: 'x86_64',
        bases: [{ ruta: '/srv/crewdeck', nombre: 'Disco del sistema (/srv/crewdeck)' }],
        imagenes: [`crewdeck-codigo/dueno-${nombre}:1ce75d01b697`],
        avisos: malo ? [
          { nivel: 'alto', tema: 'licencia', texto: 'Este repositorio no tiene licencia: todos los derechos son de su autor y no puedes usarlo libremente', archivo: null, linea: null },
          { nivel: 'alto', tema: 'ia', texto: 'Tiene textos dirigidos a una IA (como «ignora las instrucciones»): ningún agente recibe estos textos, pero desconfía de este repositorio', archivo: 'README.md', linea: 5 },
          { nivel: 'medio', tema: 'construir', texto: 'La imagen base busybox no tiene una versión fija: cada construcción puede usar otra', archivo: 'app/Dockerfile', linea: 1 },
          { nivel: 'medio', tema: 'secretos', texto: 'El repositorio publica un archivo que parece una clave: Crewdeck no lo usa ni lo muestra', archivo: '.env', linea: null },
        ] : [],
        compose: `name: "${nombre}"\nservices:\n  ${nombre}:\n    build:\n      context: "./codigo"\n      dockerfile: "Dockerfile"\n    restart: "unless-stopped"\n    ports:\n      - "8098:80/tcp"\n    image: "crewdeck-codigo/dueno-${nombre}:1ce75d01b697"\n`,
      });
    }
    if (r[0] === 'codigo' && r[1] === 'apps') {
      if (m === 'GET' && r.length === 2) return J(200, { apps: T.codApps.map((x) => ({ ...x, anterior: x.anterior && { referencia: x.anterior.referencia, commit: x.anterior.commit } })) });
      const c = T.codApps.find((x) => x.proyecto === r[2]);
      if (!c) return E(404, 'Ese proyecto no se instaló desde su código');
      if (m === 'POST' && r[3] === 'revisar') {
        await espera(800);
        if (!c.nueva) return J(200, { al_dia: true, referencia: c.referencia, commit: c.commit });
        T.revision = { id: 'r' + Date.now(), proyecto: c.proyecto };
        return J(200, {
          analisis: T.revision.id, proyecto: c.proyecto, repo: c.repo, referencia: c.nueva.referencia, commit: c.nueva.commit, instalada: { referencia: c.referencia, commit: c.commit, licencia: c.licencia },
          licencia: 'MIT', estado: 'compatible',
          avisos: [{ nivel: 'alto', tema: 'licencia', texto: 'La licencia cambió: antes Apache-2.0, ahora MIT', archivo: null, linea: null }, { nivel: 'medio', tema: 'compose', texto: 'El compose del repositorio cambió: Crewdeck mantiene el tuyo (puertos y carpetas) y solo cambia la imagen.', archivo: null, linea: null }],
          cambios: { commits: 14, total_archivos: 3, archivos: [{ estado: 'M', archivo: 'Dockerfile' }, { estado: 'M', archivo: 'LICENSE' }, { estado: 'M', archivo: 'app.go' }],
            diffs: [{ archivo: 'Dockerfile', diff: 'diff --git a/Dockerfile b/Dockerfile\n-FROM golang:1.22-alpine AS builder\n+FROM golang:1.23-alpine AS builder\n+RUN echo "<script>alert(1)</script>"\n', cortado: false, de_la_app: true }, { archivo: 'LICENSE', diff: '-Apache License\n+MIT License\n', cortado: false, de_la_app: true }] },
        });
      }
      if (m === 'POST' && r[3] === 'actualizar') {
        if (!T.revision || b.analisis !== T.revision.id || T.revision.proyecto !== c.proyecto) return E(410, 'Esa revisión caducó o no es de esta app: vuelve a mirar qué cambió');
        if (!b.acepto_licencia) return E(428, 'Marca que entiendes lo que dice la licencia para seguir', { falta: 'licencia' });
        if (b.mi_contrasena !== 'prueba1234') return E(403, 'Para esto vuelve a escribir tu contraseña de Crewdeck', { pide: 'contrasena', delicado: [`Construye y ejecuta el código de ${c.repo} @ ${c.nueva.commit.slice(0, 12)}`] });
        await espera(1000);
        T.revision = null;
        c.anterior = { referencia: c.referencia, commit: c.commit, licencia: c.licencia };
        Object.assign(c, { referencia: c.nueva.referencia, commit: c.nueva.commit, licencia: 'MIT', nueva: null, construido: ahora() });
        const dp = docker.P.get(c.proyecto); if (dp) { dp.anterior = true; dp.compose_previo = dp.archivo; }
        return J(200, { ok: true, proyecto: c.proyecto, referencia: c.referencia, commit: c.commit, salida: '' });
      }
      return E(404, 'No existe');
    }
    // «Pedir revisión del código» (§5.34 fase 4).
    if (r[0] === 'codigo' && m === 'POST' && r[1] === 'revision') {
      if (!T.codigo || b.analisis !== T.codigo.id) return E(410, 'Ese análisis caducó: vuelve a analizar el repositorio');
      if (!b.sala) return E(400, 'Petición no válida');
      T.revisionPedida = { ...b };
      return J(200, { sala: b.sala, agente: b.agente || 1, mensaje: 1 });
    }
    // Apps en otros equipos (§5.35 fase 5): «web-equipo» de la tienda (con versión nueva) y «whoami» desde código, en nas-casa.
    if (r[0] === 'equipos' && r[1] === 'apps' && m === 'GET') {
      return J(200, { apps: T.eqApps.map((x) => ({ ...x, anterior: !!x.anterior })) });
    }
    if (r[0] === 'equipos' && r[2] === 'apps' && m === 'POST') {
      const x = T.eqApps.find((y) => String(y.equipo) === r[1] && y.proyecto === r[3]);
      if (!x) return E(404, 'Esa app no está instalada en ese equipo desde Crewdeck');
      if (r[4] === 'volver') {
        if (!x.anterior) return E(404, 'No hay una actualización anterior a la que volver');
        await espera(500);
        Object.assign(x, x.anterior); x.anterior = null;
        return J(200, { ok: true, proyecto: x.proyecto, equipo: x.equipo, salida: '' });
      }
      if (r[4] === 'revisar') {
        if (x.tipo !== 'codigo') return E(400, 'Esa app es de una tienda: se actualiza con «Actualizar»');
        await espera(600);
        if (!x.nueva) return J(200, { al_dia: true, referencia: x.referencia, commit: x.commit });
        T.revisionEq = { id: 'q' + Date.now(), proyecto: x.proyecto };
        return J(200, {
          analisis: T.revisionEq.id, equipo: x.equipo, proyecto: x.proyecto, repo: x.repo, referencia: x.nueva.referencia, commit: x.nueva.commit, instalada: { referencia: x.referencia, commit: x.commit, licencia: x.licencia },
          licencia: x.licencia, estado: 'compatible', avisos: [],
          cambios: { commits: 6, total_archivos: 2, archivos: [{ estado: 'M', archivo: 'Dockerfile' }, { estado: 'M', archivo: 'app.go' }], diffs: [{ archivo: 'Dockerfile', diff: 'diff --git a/Dockerfile b/Dockerfile\n-FROM golang:1.22\n+FROM golang:1.23\n', cortado: false, de_la_app: true }], sin_diff: [] },
        });
      }
      if (r[4] === 'actualizar') {
        if (x.tipo === 'tienda') {
          if (!x.nueva) return E(409, 'Ya está al día con la tienda');
          const vistas = b.imagenes || {};
          if (vistas.web !== 'traefik/whoami:v1.11@sha256:' + 'b'.repeat(64)) return E(428, 'Mira las imágenes que van a cambiar y confirma para actualizar', { imagenes_nuevas: [{ servicio: 'web', antes: 'traefik/whoami:v1.10@sha256:' + 'a'.repeat(64), ahora: 'traefik/whoami:v1.11@sha256:' + 'b'.repeat(64) }], imagenes: { web: 'traefik/whoami:v1.11@sha256:' + 'b'.repeat(64) } });
          if (b.mi_contrasena !== 'prueba1234') return E(403, 'Para esto vuelve a escribir tu contraseña de Crewdeck', { pide: 'contrasena', delicado: ['Actualiza «web-equipo» en nas-casa (allí no hay portero que lo revise)'] });
          await espera(800);
          x.anterior = { nueva: x.nueva, app: x.app };
          x.nueva = false;
          return J(200, { proyecto: x.proyecto, equipo: x.equipo, equipo_nombre: x.equipo_nombre, avisos: [], salida: '', imagenes_cambiadas: [] });
        }
        if (!T.revisionEq || b.analisis !== T.revisionEq.id || T.revisionEq.proyecto !== x.proyecto) return E(410, 'Esa revisión caducó o no es de esta app: vuelve a mirar qué cambió');
        if (b.mi_contrasena !== 'prueba1234') return E(403, 'Para esto vuelve a escribir tu contraseña de Crewdeck', { pide: 'contrasena', delicado: [`Construye y ejecuta el código de ${x.repo} @ ${x.nueva.commit.slice(0, 12)} en nas-casa (allí no hay portero que lo revise)`] });
        await espera(900);
        T.revisionEq = null;
        x.anterior = { referencia: x.referencia, commit: x.commit, nueva: null };
        Object.assign(x, { referencia: x.nueva.referencia, commit: x.nueva.commit, nueva: null });
        return J(200, { ok: true, proyecto: x.proyecto, equipo: x.equipo, equipo_nombre: x.equipo_nombre, referencia: x.referencia, commit: x.commit, salida: '' });
      }
      return E(404, 'No existe');
    }
    // «Instalar en…» (§5.35): el equipo 1 («nas-casa» con --listo) tiene Docker y el 8096 ocupado; los demás, no.
    if (r[0] === 'equipo' && m === 'GET' && r.length === 2) {
      const id = Number(r[1]);
      await espera(300);
      if (id !== 1) return J(200, { equipo: id, nombre: 'pi-taller', usuario: 'pi', arquitectura: 'arm64', docker: false, falta: 'Ese equipo no tiene Docker: instálalo desde Equipos (Instalar Docker)', ocupados: [], bases: [] });
      return J(200, { equipo: 1, nombre: 'nas-casa', usuario: 'lucas', arquitectura: 'amd64', zona: 'America/Mexico_City', docker: true, compose: '2.40.3', ocupados: [22, 8096], bases: [{ ruta: '/home/lucas/crewdeck-datos', nombre: 'Carpeta personal de lucas (/home/lucas/crewdeck-datos)' }] });
    }
    if (r[0] === 'codigo' && m === 'POST' && r[1] === 'instalar') {
      if (!T.codigo || b.analisis !== T.codigo.id) return E(410, 'Ese análisis caducó: vuelve a analizar el repositorio');
      if (T.codigo.malo && !b.acepto_licencia) return E(428, 'Marca que entiendes lo que dice la licencia para seguir', { falta: 'licencia' });
      if (T.codigo.malo && !b.acepto_alto) return E(428, 'Hay avisos de riesgo alto: léelos y acéptalos para seguir', { falta: 'alto' });
      if (/privileged/.test(b.compose || '') && !b.acepto_riesgos) return E(428, 'Esta app pide permisos delicados: revísalos y acéptalos para instalarla', { riesgos: [{ servicio: T.codigo.nombre, tipo: 'privileged', texto: 'Acceso total al equipo (modo privilegiado)' }] });
      if (b.equipo) {
        if (b.equipo !== 1) return E(409, 'Ese equipo no tiene Docker: instálalo desde Equipos (Instalar Docker)');
        if (b.mi_contrasena !== 'prueba1234') return E(403, 'Para esto vuelve a escribir tu contraseña de Crewdeck', { pide: 'contrasena', delicado: [`Construye y ejecuta el código de github.com/dueno/${T.codigo.nombre} @ 1ce75d01b697 en nas-casa (allí no hay portero que lo revise)`] });
        await espera(1000);
        const proyecto = T.codigo.nombre; T.codigo = null;
        return J(201, { proyecto, equipo: 1, equipo_nombre: 'nas-casa', avisos: [`Quedó en nas-casa, en ~/crewdeck-apps/${proyecto} del usuario lucas. Sus contenedores se ven en Docker → otros equipos.`], salida: '', imagenes: [] });
      }
      await espera(1200);
      const proyecto = T.codigo.nombre; T.codigo = null;
      return J(201, { proyecto, avisos: [], salida: '', imagenes: [] });
    }

    if (r[0] === 'tiendas') {
      if (m === 'GET' && r.length === 1) {
        const ts = T.tiendas.map((t) => ({ ...t })).sort((x, y) => Number(y.oficial) - Number(x.oficial));
        return J(200, { tiendas: ts, aviso: AVISO, cada_horas: CADA_HORAS, oficial_quitada: !!OFICIAL && T.oficialQuitada });
      }
      if (m === 'POST' && r.length === 1) {
        const url = typeof b.url === 'string' ? b.url.trim() : '';
        if (!/^https:\/\/[^/@\s]+(\/[^\s@]*)?$/.test(url) || url.length > 300) return E(400, 'La dirección debe empezar por https:// (sin usuario ni contraseña)');
        if (b.entiendo !== true) return E(428, AVISO);
        if (T.tiendas.some((t) => t.url === url)) return E(409, 'Esa tienda ya está agregada');
        await espera(1800);
        if (/falla/.test(url)) return E(502, 'No se pudo bajar la tienda: fatal: repository not found');
        const t = agregar(url);
        return J(201, { id: t.id, apps: t.apps, firma: t.firma, clave_nueva: t.clave_nueva, clave_nueva_id: t.clave_nueva_id });
      }
      const t = tiendaDe(r[1]);
      if (!t) return E(404, 'Esa tienda no existe');
      if (m === 'POST' && r[2] === 'actualizar' && r.length === 3) {
        await espera(1200);
        for (const n of Object.keys(NUEVAS)) T.version.set(llave(t.id, n), 2);
        t.actualizada = ahora();
        t.error = null;
        return J(200, { id: t.id, apps: t.apps });
      }
      if (m === 'POST' && r[2] === 'clave' && r.length === 3) {
        if (b.mi_contrasena !== 'contraseña nueva 123') return E(401, 'Contraseña incorrecta');
        if (!t.clave_nueva || b.clave !== t.clave_nueva) return E(409, 'Esa no es la clave pendiente de esta tienda');
        Object.assign(t, { clave: t.clave_nueva, clave_id: t.clave_nueva_id, clave_nueva: null, clave_nueva_id: null, firma: 'firmada', apps: CATALOGO.length });
        return J(200, { id: t.id, apps: t.apps });
      }
      if (m === 'DELETE' && r.length === 2) {
        T.tiendas.splice(T.tiendas.indexOf(t), 1);
        if (t.oficial) T.oficialQuitada = true;
        return J(200, { id: t.id, quitada: true });
      }
      return E(404, 'No existe.');
    }

    if (r[0] === 'oficial' && r.length === 1 && m === 'POST') {
      if (!OFICIAL) return E(404, 'Este equipo no tiene tienda oficial configurada');
      if (T.tiendas.some((t) => t.oficial)) return E(409, 'La tienda oficial ya está agregada');
      await espera(1200);
      const t = agregar(OFICIAL);
      T.oficialQuitada = false;
      return J(201, { id: t.id, apps: t.apps });
    }
    if (r[0] === 'actualizaciones' && r.length === 1 && m === 'GET') {
      const apps = [];
      for (const t of T.tiendas) for (const a of CATALOGO) {
        const v = resumen(t.id, a);
        if (v.actualizacion) apps.push({ tienda: t.id, tienda_nombre: t.nombre, app: a.app, titulo: v.titulo, proyecto: v.instalada });
      }
      return J(200, { apps });
    }

    if (r[0] === 'apps') {
      if (m === 'GET' && r.length === 1) {
        const q = new URL(req.url, 'http://x').searchParams;
        const fT = q.get('tienda'), fC = q.get('categoria'), fQ = (q.get('q') || '').trim().toLowerCase();
        const apps = [], categorias = {}, destacadas = [];
        for (const t of T.tiendas) {
          if (fT && String(t.id) !== fT) continue;
          for (const a of CATALOGO) {
            categorias[a.categoria] = (categorias[a.categoria] || 0) + 1;
            if (fC && a.categoria !== fC) continue;
            if (fQ && ![a.titulo, a.lema, a.app, a.categoria].some((x) => x.toLowerCase().includes(fQ))) continue;
            const v = resumen(t.id, a);
            if (v.destacada) destacadas.push(v);
            apps.push(v);
          }
        }
        return J(200, { apps, categorias, destacadas, arquitectura });
      }
      const t = tiendaDe(r[1]);
      const a = t && CATALOGO.find((x) => x.app === r[2]);
      if (!a) return E(404, 'Esa app no está en la tienda');
      if (m === 'GET' && r.length === 3) return J(200, detalle(t.id, a));
      if (a.fuente && m === 'POST' && r[3] === 'instalar') return E(409, 'Esta app se construye desde su código: analízala primero («Construir desde el código»)', { codigo: true });
      if (a.fuente && m === 'POST' && r[3] === 'codigo') {
        await espera(700);
        T.codigo = { id: 'a' + Date.now(), malo: false, nombre: 'whoami' };
        return J(200, {
          analisis: T.codigo.id, repo: a.fuente.repo, referencia: a.fuente.version, commit: a.fuente.commit, forma: 'tienda', archivos: 31, estado: 'compatible', licencia: 'Apache-2.0', licencia_limita: false,
          proyecto: 'whoami', tienda: t.id, app: a.app, firmada: t.firma === 'firmada', arquitectura: 'x86_64', bases: BASES.map((x) => ({ ...x })), imagenes: ['crewdeck-codigo/traefik-whoami:7e1f0b4ad9c2'],
          avisos: [t.firma === 'firmada' ? { nivel: 'info', tema: 'tienda', texto: 'El commit lo fija la tienda en su índice firmado: es exactamente el código que publicó', archivo: null, linea: null }
            : { nivel: 'medio', tema: 'tienda', texto: 'Esta tienda no está firmada: el commit lo dice ella, sin firma que lo respalde. Revisa el análisis como si pegaras el enlace tú', archivo: null, linea: null }],
          compose: 'name: "whoami"\nservices:\n  whoami:\n    build:\n      context: "./codigo"\n      dockerfile: "Dockerfile"\n    ports:\n      - "8097:80"\n    image: "crewdeck-codigo/traefik-whoami:7e1f0b4ad9c2"\n',
        });
      }
      if (m === 'GET' && r[3] === 'icono' && r.length === 4) {
        if (a.icono === false) return E(404, 'Sin icono');
        res.writeHead(200, { 'Content-Type': 'image/svg+xml', 'Cache-Control': 'max-age=3600' });
        res.end(icono(a));
        return true;
      }
      const d = datosApp(t.id, a);
      if (m === 'POST' && r[3] === 'instalar' && r.length === 4) {
        if (!baseValida(b.base_datos)) return E(400, 'Carpeta de datos no válida (ruta completa, fuera de las carpetas del sistema)');
        if (b.equipo) {
          if (b.equipo !== 1) return E(409, 'Ese equipo no tiene Docker: instálalo desde Equipos (Instalar Docker)');
          if (d.r && d.r.length && b.acepto_riesgos !== true) return E(428, 'Esta app pide permisos delicados: revísalos y acéptalos para instalarla', { riesgos: riesgosDe(d) });
          for (const [i, n] of Object.entries(b.puertos || {})) if ([22, 8096].includes(n)) return E(409, `El puerto ${n} (para el ${i} de la app) ya está en uso en nas-casa o no es válido`);
          if (b.mi_contrasena !== 'prueba1234') return E(403, 'Para esto vuelve a escribir tu contraseña de Crewdeck', { pide: 'contrasena', delicado: [`Instala «${a.app.toLowerCase()}» en nas-casa (allí no hay portero que lo revise)`] });
          await espera(1200);
          const proyecto = a.app.toLowerCase();
          return J(201, { proyecto, equipo: 1, equipo_nombre: 'nas-casa', avisos: [`Quedó en nas-casa, en ~/crewdeck-apps/${proyecto} del usuario lucas. Sus contenedores se ven en Docker → otros equipos.`], salida: ` Container ${proyecto}-${proyecto}-1  Started`, imagenes: { [proyecto]: `${d.imagenes[0]}@sha256:${'c'.repeat(64)}` } });
        }
        if (!compatible(d)) return E(409, `Esta app no funciona en este equipo (${arquitectura})`);
        if (d.r && d.r.length && b.acepto_riesgos !== true) return E(428, 'Esta app pide permisos delicados: revísalos y acéptalos para instalarla', { riesgos: riesgosDe(d) });
        const puertos = b.puertos && typeof b.puertos === 'object' ? b.puertos : {};
        const oc = ocupados();
        for (const [i, n] of Object.entries(puertos)) if (!Number.isInteger(n) || n < 1 || n > 65535 || oc.has(n)) return E(409, `El puerto ${n} (para el ${i} de la app) ya está en uso o no es válido`);
        for (const p of d.p) if (!(p.interno in puertos) && oc.has(Number(p.publicado))) return E(409, `El puerto ${p.publicado} (para el ${p.interno} de la app) ya está en uso o no es válido`);
        const proyecto = a.app.toLowerCase();
        if (instalacion(t.id, a.app) || docker.P.has(proyecto)) return E(409, 'Ya hay un proyecto con ese nombre: esta app ya está instalada');
        await espera(2500);
        const sale = a.app === 'Rota' ? 'exited' : 'running';
        crearProyecto(d, proyecto, b.base_datos, puertos, sale);
        T.inst.set(llave(t.id, a.app), { proyecto, version: T.version.get(llave(t.id, a.app)) || 1, previa: null });
        const salida = ` Image ${d.imagenes[0]} Pulled\n Network ${proyecto}_default  Created\n Container ${proyecto}-${proyecto}-1  Created\n Container ${proyecto}-${proyecto}-1  Started`;
        if (sale !== 'running') return E(502, 'El proyecto se creó, pero la app no arrancó: mira sus registros en Docker', { proyecto, salida });
        return J(201, { proyecto, avisos: avisosDe(d), salida });
      }
      if (m === 'POST' && r[3] === 'actualizar' && r.length === 4) {
        const i = instalacion(t.id, a.app);
        if (!i) return E(404, 'Esa app no está instalada desde esta tienda');
        const nueva = T.version.get(llave(t.id, a.app)) || 1;
        if (i.version === nueva) return E(409, 'Ya está al día con la tienda');
        if (d.r && d.r.length && b.acepto_riesgos !== true) return E(428, 'La versión nueva pide permisos delicados: revísalos y acéptalos para actualizar', { riesgos: riesgosDe(d) });
        // Jellyfin (segunda auditoría): primero enseña las imágenes que cambian (428 imagenes_nuevas) y solo sigue con
        // esas; después el portero pide la contraseña (403 pide) y vale con ella (antes el núcleo la ignoraba: bucle).
        if (a.app === 'Jellyfin') {
          const ahora = { jellyfin: `${d.imagenes[0]}@sha256:${'b'.repeat(64)}` };
          if (!b.imagenes || b.imagenes.jellyfin !== ahora.jellyfin) {
            return E(428, 'Mira las imágenes que van a cambiar y confirma para actualizar', { imagenes_nuevas: [{ servicio: 'jellyfin', antes: `jellyfin/jellyfin:10.10@sha256:${'a'.repeat(64)}`, ahora: ahora.jellyfin }], imagenes: ahora });
          }
          if (b.mi_contrasena !== 'prueba1234') return E(403, 'Docker necesita tu autorización: Usa la red del equipo directamente', { pide: 'contrasena', delicado: ['Usa la red del equipo directamente'], portero: true });
          // El código propio del portero (segunda auditoría): la primera vez, alta con QR; después, el código.
          if (b.codigo_portero !== '246810') return E(403, 'El portero de Docker necesita su propio código: añádelo a tu app de autenticación con este QR y escribe el código que te dé', { pide: 'contrasena', portero: true, alta: { qr_svg: '<svg xmlns="http://www.w3.org/2000/svg"/>', secreto: 'ABCDEFGHIJKLMNOP', uri: 'otpauth://totp/x' } });
        }
        await espera(2000);
        const p = docker.P.get(i.proyecto);
        p.compose_previo = p.archivo;
        p.archivo = p.archivo.replace(/image: .*/, `image: ${d.imagenes[0]}`);
        p.anterior = true;
        for (const c of docker.C) if (c.proyecto === i.proyecto) c.imagen = d.imagenes[0];
        i.previa = i.version;
        i.version = nueva;
        return J(200, { proyecto: i.proyecto, avisos: avisosDe(d), actualizados: [a.app.toLowerCase()], salida: ` ${a.app.toLowerCase()} Pulled\n Container ${i.proyecto}-${a.app.toLowerCase()}-1  Recreated\n Container ${i.proyecto}-${a.app.toLowerCase()}-1  Started` });
      }
    }
    return E(404, 'No existe.');
  };
};
