/* API falsa de la fase 6 (V1 y V2): máquinas virtuales (/api/vms…). Contrato en PLAN-FASE6.md.
   Opciones: --vms               motor instalado y cuatro máquinas: «Home Assistant» (encendida), «Pruebas» (apagada), «Windows» (pausada) y «vieja» (creada fuera)
             --vms-vacia         motor instalado, sin máquinas
             --vms-sin-virt      el procesador no tiene la virtualización activa (y falta el motor)
   Sin opciones, falta instalar el motor. Una máquina con «terca» en el nombre no hace caso a «apagar».
   POST /api/_prueba/vms {estado:[id, estado]} cambia una desde fuera; {motor:true} lo instala; {fallar:texto} hace fallar la próxima orden con 409; {vistas:true} devuelve cuántas listas se han pedido.
   V2: ISO (lista, subir, descargar con progreso, borrar; «falso.iso» no es un ISO), crear, cambiar, agrandar disco y borrar (contraseña «prueba1234»). */
'use strict';
module.exports = ({ json, error, opcion }) => {
  const GB = 1024 ** 3, ahora = () => Math.floor(Date.now() / 1000), subs = new Set();
  const con = opcion('vms'), V = { motor: con || opcion('vms-vacia'), virt: !opcion('vms-sin-virt'), vms: [], fallar: '', vistas: 0, perm: {}, pruebas: {} };
  const id = (n) => `0c6f1f2a-7d1b-4c55-9a01-00000000000${n}`;
  const una = (n, nombre, x) => ({ id: id(n), nombre, sistema: 'linux', estado: 'apagada', desde: ahora() - 2 * 86400, cpu: 2, ram: 2 * GB, discos: [{ nombre: 'principal', tamano: 20 * GB, ocupa: 3.4 * GB }], ip: null, red: 'nat', al_arrancar: false, instantaneas: 0, agentes: [], de_fuera: false, ...x });
  if (con) V.vms = [
    una(1, 'Home Assistant', { estado: 'encendida', desde: ahora() - 11 * 86400, red: 'casa', ip: '192.168.0.61', al_arrancar: true, discos: [{ nombre: 'principal', tamano: 32 * GB, ocupa: 9.1 * GB }] }),
    una(2, 'Pruebas', { ram: 4 * GB, instantaneas: 3, agentes: ['Claude A'] }),
    una(3, 'Windows terca', { sistema: 'windows', estado: 'pausada', desde: ahora() - 5400, cpu: 4, ram: 8 * GB, ip: '192.168.100.40', discos: [{ nombre: 'principal', tamano: 80 * GB, ocupa: 31 * GB }, { nombre: 'datos', tamano: 40 * GB, ocupa: 2 * GB }] }),
    una(4, 'vieja', { estado: 'encendida', desde: ahora() - 3600, ip: '192.168.100.9', de_fuera: true }),
  ];
  V.isos = con ? [{ nombre: 'ubuntu-24.04.3-live-server-amd64.iso', tamano: 3.1 * GB }] : [];
  V.trabajos = []; V.n = 10; V.inst = {}; V.plantillas = []; V.k = 0;
  const CONOCIDOS = [['alpine', 'Alpine Linux (virtual, muy ligero)', 'alpine-virt-3.25.1-x86_64.iso'], ['debian', 'Debian (instalación por red)', 'debian-13.2.0-amd64-netinst.iso'], ['ubuntu-server', 'Ubuntu Server 24.04 LTS', 'ubuntu-24.04.3-live-server-amd64.iso']];
  const NOMBRE = /^(?![-. ])[\p{L}\p{N} ._-]{1,40}$/u, ISO = /^(?![.-])[A-Za-z0-9._+-]{1,116}\.iso$/i;
  const usaIso = (n) => V.vms.some((v) => v.iso === n);
  const viva = (v) => ['encendida', 'pausada', 'apagando'].includes(v.estado);
  const emitir = (v) => { for (const r of subs) r.write(`event: vm\ndata: ${JSON.stringify({ id: v.id, estado: v.estado })}\n\n`); };
  const pasar = (v, e) => { v.estado = e; v.desde = ahora(); if (!viva(v)) v.ip = null; emitir(v); };
  const luego = (v, ms, f) => { clearTimeout(v.t); Object.defineProperty(v, 't', { value: setTimeout(f, ms), enumerable: false, configurable: true, writable: true }); };
  const libre = () => 24 * GB - V.vms.filter(viva).reduce((n, v) => n + v.ram, 0);
  // Desde qué estados vale cada acción.
  const VALE = { encender: ['apagada', 'error'], apagar: ['encendida'], forzar: ['encendida', 'pausada', 'apagando', 'error'], pausar: ['encendida'], seguir: ['pausada'], reiniciar: ['encendida'] };
  function hacer(v, a) {
    if (a === 'encender') luego(v, 250, () => { pasar(v, 'encendida'); luego(v, 1200, () => { v.ip = '192.168.100.77'; }); });
    if (a === 'seguir') luego(v, 120, () => pasar(v, 'encendida'));
    if (a === 'pausar') luego(v, 120, () => pasar(v, 'pausada'));
    if (a === 'forzar') luego(v, 120, () => pasar(v, 'apagada'));
    if (a === 'apagar') { pasar(v, 'apagando'); if (!/terca/.test(v.nombre)) luego(v, 900, () => pasar(v, 'apagada')); }
  }
  async function apiVms(req, res, ruta, m, b, yo) {
    b = b || {};
    const di = (c, v) => (json(res, c, v), true), no = (c, t) => (error(res, c, t), true);
    if (ruta === '/api/_prueba/vms') {
      if (b.motor !== undefined) V.motor = b.motor;
      if (b.fallar !== undefined) V.fallar = b.fallar;
      if (b.estado) pasar(V.vms.find((v) => v.id === b.estado[0]), b.estado[1]);
      return di(200, { vistas: V.vistas, oyen: subs.size, perm: V.perm, pruebas: V.pruebas });
    }
    const ka = /^\/api\/agentes\/(\d+)\/vms$/.exec(ruta);
    if (ka && yo && yo.rol === 'administrador') {
      V.crearAg = V.crearAg || {};
      if (m === 'PUT') { V.crearAg[ka[1]] = !!b.crear; return di(200, { agente: Number(ka[1]), crear: !!b.crear }); }
      return di(200, { crear: !!V.crearAg[ka[1]], vms: V.vms.filter((v) => (V.perm[v.id] || {})[ka[1]] || (ka[1] === '1' && v.agentes.includes('Claude A'))).map((v) => ({ id: v.id, nivel: (V.perm[v.id] || {})[ka[1]] || 'controlar', creada: false })) });
    }
    if (!/^\/api\/vms(\/|$)/.test(ruta)) return false;
    if (!yo) return no(401, 'Inicia sesión');
    if (yo.rol !== 'administrador') return no(403, 'Solo un administrador puede hacer esto');
    // V5: qué agentes pueden usar cada máquina (agentes fijos: 1 «Claude A», 2 «Eco»)
    const k5 = /^\/api\/vms\/([0-9a-f-]{36})\/(permisos|de_pruebas)$/.exec(ruta);
    if (k5) {
      const v = V.vms.find((x) => x.id === k5[1]);
      if (!v) return no(404, 'Esa máquina no existe');
      const P = V.perm[v.id] = V.perm[v.id] || (v.agentes.includes('Claude A') ? { 1: 'controlar' } : {});
      const AG = [[1, 'Claude A'], [2, 'Eco']];
      const pintar = () => { v.agentes = AG.filter(([i]) => P[i] && P[i] !== 'prohibido').map(([, n]) => n); };
      if (k5[2] === 'permisos' && m === 'GET') return di(200, { agentes: AG.map(([i, n]) => ({ id: i, nombre: n, nivel: P[i] || 'prohibido', crear: i === 1 })), de_pruebas: !!V.pruebas[v.id], creador: null, niveles: ['prohibido', 'ver', 'controlar'] });
      if (k5[2] === 'permisos' && m === 'PUT') {
        if (!['prohibido', 'ver', 'controlar'].includes(b.nivel)) return no(400, 'Nivel no válido');
        if (!AG.some(([i]) => i === b.agente)) return no(404, 'Ese agente no existe');
        P[b.agente] = b.nivel; pintar(); V.cambiosPerm = (V.cambiosPerm || 0) + 1;
        return di(200, { agente: b.agente, vm: v.id, nivel: b.nivel });
      }
      if (k5[2] === 'de_pruebas' && m === 'PUT') { V.pruebas[v.id] = !!b.activo; return di(200, { vm: v.id, de_pruebas: !!b.activo }); }
      return no(405, 'Método no permitido');
    }
    if ((global.CREWDECK_INSTALADO || {}).vms) V.motor = true;
    const listo = V.virt && V.motor;
    if (ruta === '/api/vms' && m !== 'GET' && m !== 'POST') return no(405, 'Método no permitido');
    if (ruta === '/api/vms' && m === 'GET') {
      V.vistas++;
      return di(200, { requisitos: { listo, virtualizacion: V.virt, kvm: listo, motor: V.motor, ...(V.motor ? {} : { instalar: 'sudo crewdeck instalar-vms' }), ...(V.virt ? {} : { ayuda: 'El procesador la tiene, pero está apagada. Entra en la BIOS del equipo y activa «Intel VT-x» (a veces «Intel Virtualization Technology»).' }) },
        equipo: { nucleos: 8, ram: 32 * GB, ram_libre: libre(), disco_libre: 412 * GB }, vms: V.motor ? V.vms : [] });
    }
    if (ruta === '/api/vms/iso' && m === 'GET') return di(200, { isos: V.isos, conocidos: CONOCIDOS.map(([id, nombre, f]) => ({ id, nombre, sistema: 'linux', descargado: V.isos.some((i) => i.nombre === f) })), trabajos: V.trabajos });
    if (ruta === '/api/vms/iso' && m === 'POST') {
      const n = String(new URL(req.url, 'http://x').searchParams.get('nombre') || '').trim().replace(/ /g, '-');
      if (!ISO.test(n)) return no(400, 'El archivo tiene que ser un .iso con un nombre sencillo (letras, números, . _ + -)');
      if (n === 'falso.iso') return no(409, 'Eso no es una imagen ISO');
      if (V.isos.some((i) => i.nombre === n)) return no(409, 'Ya hay un ISO con ese nombre');
      V.isos.push({ nombre: n, tamano: b.length || 0 });
      return di(201, { nombre: n, tamano: b.length || 0 });
    }
    if (ruta === '/api/vms/iso/descargar' && m === 'POST') {
      const c = CONOCIDOS.find((x) => x[0] === b.conocido);
      if (!c) return no(404, 'Ese sistema no está en la lista');
      if (V.trabajos.some((t) => t.id.startsWith(c[0]) && ['bajando', 'comprobando'].includes(t.estado))) return no(409, 'Ya se está descargando');
      V.trabajos = V.trabajos.filter((t) => !t.id.startsWith(c[0]));
      const t = { id: `${c[0]}-${ahora()}`, nombre: c[2], estado: 'bajando', bajado: 0, total: 70 * 2 ** 20, error: null };
      V.trabajos.push(t);
      const paso = () => { t.bajado = Math.min(t.total, t.bajado + 25 * 2 ** 20); if (t.bajado < t.total) return setTimeout(paso, 300); t.estado = 'comprobando'; setTimeout(() => { t.estado = 'hecho'; V.isos.push({ nombre: c[2], tamano: t.total }); }, 300); };
      setTimeout(paso, 300);
      return di(202, { trabajo: t.id });
    }
    const ki = /^\/api\/vms\/iso\/([^/]+)$/.exec(ruta);
    if (ki && m === 'DELETE') {
      const n = decodeURIComponent(ki[1]);
      if (!V.isos.some((i) => i.nombre === n)) return no(404, 'Ese ISO no está');
      if (usaIso(n)) return no(409, 'Una máquina usa ese ISO: quítaselo primero');
      V.isos = V.isos.filter((i) => i.nombre !== n);
      return di(200, { ok: true });
    }
    // Importar un disco (ene-2027): solo desde disco:datos; «con-base» depende de otro archivo; la copia tarda ~1 s.
    if (ruta === '/api/vms/importar/revisar' && m === 'POST') {
      if (b.fuente !== 'disco:datos' || !/\.(qcow2|img|raw|vmdk|vdi|vhdx|vhd)$/i.test(b.ruta || '')) return no(400, 'Elige el archivo del disco');
      if (/con-base/.test(b.ruta)) return no(400, 'Ese disco depende de otro archivo (backing file o data-file): conviértelo antes en uno solo con «qemu-img convert»');
      return di(200, { formato: 'qcow2', virtual: 20 * GB, ocupa: 6 * GB, libre: 412 * GB });
    }
    if (ruta === '/api/vms/importar' && m === 'GET') return di(200, { importaciones: (V.imp || []).map((x) => ({ ...x, segundos: ahora() - x.empezo })) });
    if (ruta === '/api/vms/importar' && m === 'POST') {
      const nombre = String(b.nombre || '').trim();
      if (!NOMBRE.test(nombre)) return no(400, 'Nombre no válido: hasta 40 letras, números, espacios, - _ .');
      if (!['linux', 'windows', 'otro'].includes(b.sistema)) return no(400, 'Sistema no válido');
      if (!['bios', 'uefi'].includes(b.arranque || 'bios')) return no(400, 'Arranque no válido: BIOS o UEFI');
      if (V.vms.some((v) => v.nombre === nombre)) return no(409, 'Ya hay una máquina con ese nombre');
      V.imp = V.imp || [];
      const t = { id: V.imp.length + 1, nombre, estado: 'copiando', tamano: 6 * GB, empezo: ahora(), error: null, vm: null };
      V.imp.push(t); V.ultimaImportacion = b;
      setTimeout(() => {
        const v = una(V.n++, nombre, { sistema: b.sistema, cpu: b.cpu, ram: b.ram_mb * 2 ** 20, discos: [{ nombre: 'principal', tamano: 20 * GB, ocupa: 6 * GB }], al_arrancar: !!b.al_arrancar, desde: null, red: b.red || 'nat' });
        V.vms.push(v); t.estado = 'hecho'; t.vm = v.id;
      }, 1200);
      return di(202, { id: t.id, estado: 'copiando', tamano: t.tamano });
    }
    const comprobar = (cpu, ram, disco) => cpu < 1 || cpu > 8 ? 'CPU: entre 1 y 8 (los núcleos del servidor)' : ram < 256 || ram + 1024 > 32768 ? 'RAM: entre 256 MB y 31744 MB (al servidor le queda al menos 1 GB)' : disco !== undefined && (disco < 1 || disco > 402) ? 'Disco: entre 1 GB y 402 GB (deja 10 GB libres)' : '';
    if (ruta === '/api/vms' && m === 'POST') {
      const nombre = String(b.nombre || '').trim();
      if (!NOMBRE.test(nombre)) return no(400, 'Nombre no válido: hasta 40 letras, números, espacios, - _ .');
      if (!['linux', 'windows', 'otro'].includes(b.sistema)) return no(400, 'Sistema no válido');
      const mal = comprobar(b.cpu, b.ram_mb, b.disco_gb);
      if (mal) return no(400, mal);
      if (b.iso && !V.isos.some((i) => i.nombre === b.iso)) return no(400, 'Ese ISO no está');
      const pl = b.plantilla && V.plantillas.find((x) => x.id === b.plantilla);
      if (b.plantilla && !pl) return no(404, 'Esa plantilla no existe');
      if (pl && b.disco_gb < pl.disco_gb) return no(400, `Disco: al menos ${pl.disco_gb} GB, lo que tiene la plantilla`);
      if (V.vms.some((v) => v.nombre === nombre)) return no(409, 'Ya hay una máquina con ese nombre');
      if (b.red !== undefined && !['nat', 'casa'].includes(b.red)) return no(400, 'Red no válida');
      const v = una(V.n++, nombre, { sistema: b.sistema, cpu: b.cpu, ram: b.ram_mb * 2 ** 20, discos: [{ nombre: 'principal', tamano: b.disco_gb * GB, ocupa: 200704 }], al_arrancar: !!b.al_arrancar, desde: null, red: b.red || 'nat' });
      v.id = `0c6f1f2a-7d1b-4c55-9a01-0000000000${v.id.slice(-2).padStart(2, '0')}`;
      Object.defineProperty(v, 'iso', { value: b.iso || null, enumerable: false, writable: true });
      V.vms.push(v);
      return di(201, { id: v.id });
    }
    // V4: instantáneas y plantillas
    if (ruta === '/api/vms/plantillas' && m === 'GET') return di(200, { plantillas: V.plantillas });
    const kp = /^\/api\/vms\/plantillas\/([a-z0-9]+)$/.exec(ruta);
    if (kp && m === 'DELETE') {
      if (!V.plantillas.some((x) => x.id === kp[1])) return no(404, 'Esa plantilla no existe');
      V.plantillas = V.plantillas.filter((x) => x.id !== kp[1]);
      return di(200, { ok: true });
    }
    const ks = /^\/api\/vms\/([0-9a-f-]{36})\/(instantaneas|plantilla)(?:\/(c[a-z0-9]+))?(\/volver)?$/.exec(ruta);
    if (ks) {
      const v = V.vms.find((x) => x.id === ks[1]);
      if (!v) return no(404, 'Esa máquina no existe');
      if (v.de_fuera) return no(409, 'Esta máquina se creó fuera de Crewdeck: aquí solo se mira');
      const l = V.inst[v.id] = V.inst[v.id] || [];
      if (ks[2] === 'instantaneas' && !ks[3] && m === 'GET') return di(200, { instantaneas: l });
      if (m !== 'GET' && m !== 'DELETE' && v.estado !== 'apagada') return no(409, 'Apágala primero');
      if (ks[2] === 'plantilla' && m === 'POST') {
        if (!NOMBRE.test(String(b.nombre || ''))) return no(400, 'Nombre no válido');
        if (V.plantillas.some((x) => x.nombre === b.nombre)) return no(409, 'Ya hay una plantilla con ese nombre');
        const id = `p${ahora()}${++V.k}`;
        V.plantillas.push({ id, nombre: b.nombre, sistema: v.sistema, cpu: v.cpu, ram_mb: v.ram / 2 ** 20, disco_gb: Math.round(v.discos[0].tamano / GB), tamano: v.discos[0].ocupa, creada: ahora() });
        return di(201, { id });
      }
      if (!ks[3] && m === 'POST') {
        if (!NOMBRE.test(String(b.nombre || ''))) return no(400, 'Nombre no válido: hasta 40 letras, números, espacios, - _ .');
        const id = `c${ahora()}${++V.k}`;
        l.forEach((x) => { x.actual = false; });
        l.push({ id, nombre: b.nombre, creada: ahora() - 60 * (10 - V.k), actual: true });
        v.instantaneas = l.length;
        return di(201, { id });
      }
      const x = ks[3] && l.find((y) => y.id === ks[3]);
      if (!x) return no(404, 'Esa instantánea no existe');
      if (ks[4] && m === 'POST') {
        if (b.mi_contrasena !== 'prueba1234') return no(403, 'La contraseña no es correcta');
        if (v.estado !== 'apagada') return no(409, 'Apágala primero');
        l.forEach((y) => { y.actual = y === x; });
        return di(200, { ok: true });
      }
      if (!ks[4] && m === 'DELETE') { V.inst[v.id] = l.filter((y) => y !== x); v.instantaneas = V.inst[v.id].length; return di(200, { ok: true }); }
      return no(405, 'Método no permitido');
    }
    const kv = /^\/api\/vms\/([0-9a-f-]{36})(\/disco)?$/.exec(ruta);
    if (kv) {
      const v = V.vms.find((x) => x.id === kv[1]);
      if (!v) return no(404, 'Esa máquina no existe');
      if (v.de_fuera) return no(409, 'Esta máquina se creó fuera de Crewdeck: aquí solo se mira');
      if (v.estado !== 'apagada') return no(409, 'Apágala primero');
      if (kv[2] && m === 'POST') {
        const actual = Math.round(v.discos[0].tamano / GB);
        if (!(b.tamano_gb > actual)) return no(409, `Solo se puede agrandar: ahora tiene ${actual} GB`);
        v.discos[0].tamano = b.tamano_gb * GB;
        return di(200, { tamano_gb: b.tamano_gb });
      }
      if (!kv[2] && m === 'PUT') {
        if (b.nombre !== undefined && b.nombre !== null && !NOMBRE.test(String(b.nombre).trim())) return no(400, 'Nombre no válido: hasta 40 letras, números, espacios, - _ .');
        const mal = comprobar(b.cpu ?? v.cpu, b.ram_mb ?? v.ram / 2 ** 20);
        if (mal) return no(409, mal);
        if (b.iso && !V.isos.some((i) => i.nombre === b.iso)) return no(409, 'Ese ISO no está');
        if (b.nombre) v.nombre = String(b.nombre).trim();
        if (b.cpu) v.cpu = b.cpu;
        if (b.ram_mb) v.ram = b.ram_mb * 2 ** 20;
        if (b.red !== undefined && !['nat', 'casa'].includes(b.red)) return no(400, 'Red no válida');
        if (b.red) v.red = b.red;
        if (b.iso !== undefined && b.iso !== null) Object.defineProperty(v, 'iso', { value: b.iso || null, enumerable: false, writable: true });
        return di(200, { ok: true });
      }
      if (!kv[2] && m === 'DELETE') {
        if (b.mi_contrasena !== 'prueba1234') return no(403, 'La contraseña no es correcta');
        if (b.nombre !== v.nombre) return no(409, 'Escribe el nombre de la máquina para borrarla');
        V.vms = V.vms.filter((x) => x !== v);
        emitir({ id: v.id, estado: 'borrada' });
        return di(200, { ok: true });
      }
      return no(405, 'Método no permitido');
    }
    const k = /^\/api\/vms\/([0-9a-f-]{36})\/(encender|apagar|forzar|pausar|seguir|reiniciar|arranque)$/.exec(ruta);
    const v = k && V.vms.find((x) => x.id === k[1]);
    if (!v) return no(404, 'Esa máquina no existe');
    if (m !== (k[2] === 'arranque' ? 'PUT' : 'POST')) return no(405, 'Método no permitido');
    if (v.de_fuera) return no(409, 'Esta máquina se creó fuera de Crewdeck: aquí solo se mira');
    if (V.fallar) { const t = V.fallar; V.fallar = ''; return no(409, t); }
    if (k[2] === 'arranque') { if (typeof b.activo !== 'boolean') return no(400, 'Falta «activo»'); v.al_arrancar = b.activo; return di(200, { ok: true }); }
    if (!VALE[k[2]].includes(v.estado)) return no(409, `No se puede: la máquina está ${v.estado}`);
    if (k[2] === 'encender' && v.ram > libre()) return no(409, 'No hay RAM libre para encenderla');
    hacer(v, k[2]);
    return di(202, { ok: true });
  }
  function suscribir(req, res, yo) { if (yo.rol !== 'administrador') return; subs.add(res); req.on('close', () => subs.delete(res)); }
  return { apiVms, suscribir };
};
