'use strict';
/*
  Discos falsos para la API de pruebas («Contrato de S3a» de PLAN-FASE2.md): GET /api/sistema/discos.
  NVMe del sistema (con /boot/efi, / y swap), HDD con datos de Crewdeck y otra partición,
  USB sin montar y un SSD con LVM dentro de un cifrado. Con --sin-lsblk responde 503.
  S3b: montar, desmontar, formatear (doble confirmación) y salud SMART. Hay un disco virtual vacío (vdb)
  y un USB montado por Crewdeck que «está en uso». Con --sin-ayudante: acciones y smart en false y 503.
  S3b RAID: mdadm siempre (salvo --sin-mdadm). Con --raid hay además dos discos virtuales libres (vdc, vdd), un HDD libre de 4 TB (sdi),
  «fotos» (md0, RAID 1 en sde+sdf, montado, sincronizando: avanza un 25 % en cada lectura) y «copias»
  (md1, RAID 5 en sdg+sdh, degradado: le falta un disco). Crear, añadir (repara con progreso) y quitar.
*/
module.exports = function crearDiscos({ json, error, opcion }) {
  const SIN = opcion('sin-lsblk');
  const SIN_AYUDANTE = opcion('sin-ayudante');
  const MDADM = !opcion('sin-mdadm');
  const CON_RAID = opcion('raid');
  const BASE = '/mnt/crewdeck';
  const FORMATOS = ['ext4', 'xfs', 'btrfs', 'exfat'];
  const espera = (ms) => new Promise((r) => setTimeout(r, ms));
  const G = 1024 ** 3;
  const p = (o) => ({ tipo: 'part', fs: null, fs_version: null, etiqueta: null, uuid: null, montajes: [], usado: null, libre: null, tam_fs: null, sistema: false, datos_crewdeck: false, protegido: false, hijos: [], ...o });
  const DISCOS = [
    { nombre: 'nvme0n1', ruta: '/dev/nvme0n1', modelo: 'Samsung SSD 970 EVO 500GB', serie: 'S466NX0K', clase: 'nvme', conexion: 'nvme', extraible: false, solo_lectura: false,
      tam: 500107862016, usado: 177 * G, tam_montado: 465 * G, sistema: true, datos_crewdeck: false, protegido: true, fs: null, montajes: [],
      particiones: [
        p({ nombre: 'nvme0n1p1', ruta: '/dev/nvme0n1p1', tam: 512 * 1024 ** 2, fs: 'vfat', fs_version: 'FAT32', uuid: 'A1B2-C3D4', montajes: ['/boot/efi'], usado: 6 * 1024 ** 2, libre: 505 * 1024 ** 2, tam_fs: 511 * 1024 ** 2, sistema: true, protegido: true }),
        p({ nombre: 'nvme0n1p2', ruta: '/dev/nvme0n1p2', tam: 457 * G, fs: 'ext4', fs_version: '1.0', uuid: 'f00d-1', montajes: ['/'], usado: 177 * G, libre: 280 * G, tam_fs: 457 * G, sistema: true, protegido: true }),
        p({ nombre: 'nvme0n1p3', ruta: '/dev/nvme0n1p3', tam: 8 * G, fs: 'swap', fs_version: '1', montajes: ['[SWAP]'], protegido: true }),
      ] },
    { nombre: 'sda', ruta: '/dev/sda', modelo: 'WDC WD40EFRX-68N32N0', serie: 'WD-WCC7K1', clase: 'hdd', conexion: 'sata', extraible: false, solo_lectura: false,
      tam: 4000787030016, usado: 3.2 * 1024 ** 4, tam_montado: 3.6 * 1024 ** 4, sistema: false, datos_crewdeck: true, protegido: true, fs: null, montajes: [],
      particiones: [
        p({ nombre: 'sda1', ruta: '/dev/sda1', tam: 3 * 1024 ** 4, fs: 'ext4', etiqueta: 'datos', montajes: ['/mnt/datos'], usado: 2.9 * 1024 ** 4, libre: 0.1 * 1024 ** 4, tam_fs: 3 * 1024 ** 4, datos_crewdeck: true, protegido: true }),
        p({ nombre: 'sda2', ruta: '/dev/sda2', tam: 0.6 * 1024 ** 4, fs: 'xfs', etiqueta: 'peliculas', montajes: ['/mnt/peliculas'], usado: 0.3 * 1024 ** 4, libre: 0.3 * 1024 ** 4, tam_fs: 0.6 * 1024 ** 4 }),
      ] },
    { nombre: 'sdb', ruta: '/dev/sdb', modelo: 'Crucial MX500', serie: null, clase: 'ssd', conexion: 'sata', extraible: false, solo_lectura: false,
      tam: 1000204886016, usado: 120 * G, tam_montado: 900 * G, sistema: false, datos_crewdeck: false, protegido: false, fs: null, montajes: [],
      particiones: [
        p({ nombre: 'sdb1', ruta: '/dev/sdb1', tam: 931 * G, fs: 'crypto_LUKS', fs_version: '2', hijos: [
          p({ nombre: 'luks-sdb1', ruta: '/dev/mapper/luks-sdb1', tipo: 'crypt', tam: 931 * G, fs: 'LVM2_member', hijos: [
            p({ nombre: 'vg0-vms', ruta: '/dev/mapper/vg0-vms', tipo: 'lvm', tam: 900 * G, fs: 'ext4', etiqueta: 'vms', montajes: ['/srv/vms'], usado: 120 * G, libre: 780 * G, tam_fs: 900 * G }),
          ] }),
        ] }),
      ] },
    { nombre: 'sdc', ruta: '/dev/sdc', modelo: 'SanDisk Ultra <USB>', serie: null, clase: 'usb', conexion: 'usb', extraible: true, solo_lectura: false,
      tam: 64 * G, usado: 0, tam_montado: 0, sistema: false, datos_crewdeck: false, protegido: false, fs: null, montajes: [],
      particiones: [p({ nombre: 'sdc1', ruta: '/dev/sdc1', tam: 64 * G, fs: 'exfat', etiqueta: 'FOTOS' })] },
    { nombre: 'mmcblk0', ruta: '/dev/mmcblk0', modelo: null, serie: null, clase: 'sd', conexion: null, extraible: true, solo_lectura: true,
      tam: 32 * G, usado: 0, tam_montado: 0, sistema: false, datos_crewdeck: false, protegido: false, fs: 'vfat', montajes: [], particiones: [] },
    { nombre: 'sdd', ruta: '/dev/sdd', modelo: 'Kingston DataTraveler', serie: null, clase: 'usb', conexion: 'usb', extraible: true, solo_lectura: false,
      tam: 128 * G, usado: 40 * G, tam_montado: 117 * G, sistema: false, datos_crewdeck: false, protegido: false, fs: null, montajes: [],
      particiones: [p({ nombre: 'sdd1', ruta: '/dev/sdd1', tam: 117 * G, fs: 'ext4', etiqueta: 'respaldos', montajes: [BASE + '/respaldos-usb', BASE + '/respaldos-usb'], usado: 40 * G, libre: 77 * G, tam_fs: 117 * G, en_uso: true })] },
    { nombre: 'vdb', ruta: '/dev/vdb', modelo: null, serie: null, clase: 'virtual', conexion: 'virtio', extraible: false, solo_lectura: false,
      tam: 2 * G, usado: 0, tam_montado: 0, sistema: false, datos_crewdeck: false, protegido: false, fs: null, montajes: [], particiones: [] },
  ];
  // ---- RAID (S3b) ----
  const RAIDS = [];
  const T = 1000 ** 4;
  const virt = (n, tam) => ({ nombre: n, ruta: '/dev/' + n, modelo: null, serie: null, clase: 'virtual', conexion: 'virtio', extraible: false, solo_lectura: false,
    tam, usado: 0, tam_montado: 0, sistema: false, datos_crewdeck: false, protegido: false, fs: null, montajes: [], particiones: [], raid: null });
  const hdd = (n, modelo, tam) => ({ ...virt(n, tam), modelo, clase: 'hdd', conexion: 'sata' });
  function nuevoRaid(md, nombre, nivel, miembros, extra) {
    const r = { nombre: md, ruta: '/dev/' + md, tipo: 'raid' + nivel, tam: 0, fs: null, fs_version: null, etiqueta: null, uuid: null, montajes: [], usado: null, libre: null, tam_fs: null,
      sistema: false, datos_crewdeck: false, protegido: false, hijos: [],
      raid: { dispositivo: '/dev/' + md, nombre, nivel: 'raid' + nivel, estado: 'clean', discos: miembros.length, activos: miembros.length, fallidos: 0, repuesto: 0, uuid: 'uuid-' + md, progreso: null,
        miembros: miembros.map((ruta) => ({ ruta, estado: 'active sync' })) }, ...extra };
    for (const ruta of miembros) { const d = DISCOS.find((x) => x.ruta === ruta); d.raid = md; d.fs = 'linux_raid_member'; d.particiones = []; d.usado = 0; d.tam_montado = 0; }
    r.tam = utiles(nivel, miembros.map((x) => DISCOS.find((d) => d.ruta === x).tam));
    RAIDS.push(r);
    return r;
  }
  function utiles(nivel, tams) {
    const n = tams.length, m = Math.min(...tams);
    return nivel === 0 ? tams.reduce((a, b) => a + b, 0) : nivel === 1 ? m : nivel === 5 ? (n - 1) * m : nivel === 6 ? (n - 2) * m : Math.floor(n / 2) * m;
  }
  if (CON_RAID) {
    DISCOS.push(virt('vdc', 4 * G), virt('vdd', 4 * G), hdd('sde', 'WDC WD20EFRX-68E', 2 * T), hdd('sdf', 'WDC WD20EFRX-68E', 2 * T), hdd('sdg', 'Seagate IronWolf 3TB', 3 * T), hdd('sdh', 'Seagate IronWolf 3TB', 3 * T), hdd('sdi', 'WDC WD40EFRX-68N', 4 * T));
    const f = nuevoRaid('md0', 'fotos', 1, ['/dev/sde', '/dev/sdf'], { fs: 'ext4', etiqueta: 'fotos', montajes: [BASE + '/fotos', BASE + '/fotos'], usado: 0.4 * T, libre: 1.4 * T, tam_fs: 1.8 * T });
    Object.assign(f.raid, { estado: 'clean, resyncing', progreso: { tipo: 'resync', porcentaje: 40.2 } });
    const c = nuevoRaid('md1', 'copias', 5, ['/dev/sdg', '/dev/sdh'], { fs: 'xfs', etiqueta: 'copias' });
    c.tam = 6 * T;
    Object.assign(c.raid, { estado: 'clean, degraded', discos: 3, activos: 2, fallidos: 0 });
  }
  // Cada lectura avanza un 25 % lo que esté sincronizando o reconstruyéndose.
  function avanzar() {
    for (const r of RAIDS) {
      const pr = r.raid.progreso;
      if (!pr) continue;
      pr.porcentaje = Math.round((pr.porcentaje + 25) * 10) / 10;
      if (pr.porcentaje >= 100) {
        r.raid.progreso = null;
        r.raid.estado = 'clean';
        r.raid.activos = r.raid.miembros.length - r.raid.repuesto;
        r.raid.miembros.forEach((x) => { if (x.estado === 'spare rebuilding') x.estado = 'active sync'; });
      }
    }
  }
  const montadoR = (r) => (r.montajes || []).length > 0 || (r.hijos || []).some((h) => (h.montajes || []).length);
  async function apiRaid(res, ruta, m, c, exigir) {
    if (ruta === '/api/sistema/raid') {
      if (m === 'GET') { avanzar(); return json(res, 200, { mdadm: MDADM, raids: RAIDS.map((r) => r.raid) }); }
      if (m !== 'POST') return error(res, 405, 'Método no permitido');
      if (!MDADM) return error(res, 409, 'Falta mdadm en este equipo (paquete mdadm)');
      const nivel = c.nivel, minimo = { 0: 2, 1: 2, 5: 3, 6: 4, 10: 4 }[nivel];
      if (!minimo) return error(res, 400, 'Nivel de RAID no válido (0, 1, 5, 6 o 10)');
      if (c.confirmar !== c.nombre) return error(res, 400, `Para confirmar escribe exactamente «${c.nombre}»`);
      if (!exigir(c.contrasena)) return error(res, 403, 'La contraseña no es correcta');
      if (typeof c.nombre !== 'string' || !/^[A-Za-z0-9_-]{1,32}$/.test(c.nombre)) return error(res, 409, 'Nombre no válido (letras, números, - y _; hasta 32)');
      const discos = [...new Set(Array.isArray(c.discos) ? c.discos : [])].sort();
      if (discos.length < minimo || discos.length > 8) return error(res, 409, `RAID ${nivel} necesita al menos ${minimo} discos (y como mucho 8)`);
      for (const ruta of discos) {
        const d = DISCOS.find((x) => x.ruta === ruta);
        if (!d) return error(res, 409, `${ruta} no es un disco entero`);
        if (d.protegido) return error(res, 409, `${ruta} es del sistema o tiene los datos de Crewdeck`);
        if (d.raid) return error(res, 409, `${ruta} ya está en otro RAID`);
        if (montados(d).length) return error(res, 409, `${ruta} tiene algo montado: desmóntalo primero`);
      }
      await espera(800);
      let n = 0; while (RAIDS.some((r) => r.nombre === 'md' + n)) n++;
      const r = nuevoRaid('md' + n, c.nombre, nivel, discos, {});
      if (nivel !== 0) Object.assign(r.raid, { estado: 'clean, resyncing', progreso: { tipo: 'resync', porcentaje: 0 } });
      return json(res, 201, r.raid);
    }
    const mm = ruta.match(/^\/api\/sistema\/raid\/(md\d{1,3})(\/anadir)?$/);
    if (!mm) return error(res, 404, 'No encontrado');
    const r = RAIDS.find((x) => x.nombre === mm[1]);
    if (mm[2]) {
      if (m !== 'POST') return error(res, 405, 'Método no permitido');
      if (!exigir(c.contrasena)) return error(res, 403, 'La contraseña no es correcta');
      if (!r) return error(res, 409, 'Ese RAID no existe');
      const d = DISCOS.find((x) => x.ruta === c.disco);
      if (!d || d.protegido || d.raid || montados(d).length) return error(res, 409, `${c.disco} no se puede usar (del sistema, montado o ya en un RAID)`);
      await espera(500);
      d.raid = r.nombre; d.fs = 'linux_raid_member'; d.particiones = [];
      if (r.raid.activos < r.raid.discos) {
        r.raid.miembros.push({ ruta: d.ruta, estado: 'spare rebuilding' });
        Object.assign(r.raid, { estado: 'clean, degraded, recovering', progreso: { tipo: 'rebuild', porcentaje: 0 } });
      } else {
        r.raid.miembros.push({ ruta: d.ruta, estado: 'spare' });
        r.raid.repuesto++;
      }
      return json(res, 200, r.raid);
    }
    if (m !== 'DELETE') return error(res, 405, 'Método no permitido');
    if (c.confirmar !== mm[1]) return error(res, 400, `Para confirmar escribe exactamente «${mm[1]}»`);
    if (!exigir(c.contrasena)) return error(res, 403, 'La contraseña no es correcta');
    if (!r) return error(res, 409, 'Ese RAID no existe');
    if (montadoR(r)) return error(res, 409, 'El RAID está montado: desmóntalo primero');
    await espera(500);
    RAIDS.splice(RAIDS.indexOf(r), 1);
    const liberados = r.raid.miembros.map((x) => x.ruta);
    for (const ruta of liberados) { const d = DISCOS.find((x) => x.ruta === ruta); if (d) { d.raid = null; d.fs = null; } }
    return json(res, 200, { dispositivo: r.ruta, liberados });
  }

  const SMART = {
    nvme0n1: { disponible: true, activado: true, bien: true, modelo: 'Samsung SSD 970 EVO 500GB', serie: 'S466NX0K', firmware: '2B2QEXE7', temperatura: 41, horas: 5120, encendidos: 812, reasignados: null, pendientes: null, irrecuperables: null, ciclos_cabezal: null, desgaste_pct: 7, errores_medio: 0, mensajes: [] },
    sda: { disponible: true, activado: true, bien: true, modelo: 'WDC WD40EFRX-68N32N0', serie: 'WD-WCC7K1', firmware: '82.00A82', temperatura: 38, horas: 31877, encendidos: 214, reasignados: 8, pendientes: 0, irrecuperables: 0, ciclos_cabezal: 57211, desgaste_pct: null, errores_medio: null, mensajes: [] },
    sdb: { disponible: true, activado: true, bien: false, modelo: 'Crucial MX500', serie: null, firmware: 'M3CR046', temperatura: 52, horas: 20410, encendidos: 1530, reasignados: 0, pendientes: 3, irrecuperables: 1, ciclos_cabezal: null, desgaste_pct: null, errores_medio: null, mensajes: ['SMART overall-health self-assessment test result: FAILED!'] },
  };
  const NO_SMART = { disponible: false, activado: false, bien: null, modelo: null, serie: null, firmware: null, temperatura: null, horas: null, encendidos: null, reasignados: null, pendientes: null, irrecuperables: null, ciclos_cabezal: null, desgaste_pct: null, errores_medio: null, mensajes: [] };

  // Recorre discos, particiones e hijos: [nodo, disco].
  function* nodos() {
    const rec = function* (n, d) { yield [n, d]; for (const h of (n.particiones || n.hijos || [])) yield* rec(h, d); };
    for (const d of DISCOS) yield* rec(d, d);
    for (const r of RAIDS) yield* rec(r, r);
  }
  // Los RAID cuentan como «disco» de sí mismos (se formatean y montan como una partición).
  const buscar = (ruta) => { for (const [n, d] of nodos()) if (n.ruta === ruta) return [n, d]; const r = RAIDS.find((x) => x.ruta === ruta); return r ? [r, r] : [null, null]; };
  const montados = (n) => { let r = [...(n.montajes || [])]; for (const h of (n.particiones || n.hijos || [])) r = r.concat(montados(h)); return r; };
  const NO_MONTABLE = ['swap', 'crypto_LUKS', 'LVM2_member', 'linux_raid_member'];
  return async function apiDiscos(req, res, ruta, m, cuerpo, yo, exigir) {
    const esRaid = ruta === '/api/sistema/raid' || ruta.startsWith('/api/sistema/raid/');
    if (!esRaid && ruta !== '/api/sistema/discos' && !ruta.startsWith('/api/sistema/discos/')) return false;
    if (!yo) return error(res, 401, 'Inicia sesión.'), true;
    if (yo.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede hacer esto'), true;
    if (SIN) return error(res, 503, 'No se encontró lsblk en el servidor'), true;
    if (ruta === '/api/sistema/discos') {
      if (m !== 'GET') return error(res, 405, 'Método no permitido'), true;
      avanzar();
      return json(res, 200, { discos: DISCOS.map((d) => ({ raid: null, ...d })), raids: RAIDS, mdadm: MDADM && !SIN_AYUDANTE, ayudante: !SIN_AYUDANTE, acciones: !SIN_AYUDANTE, smart: !SIN_AYUDANTE, formatos: SIN_AYUDANTE ? [] : FORMATOS, base_montajes: BASE }), true;
    }
    if (SIN_AYUDANTE) return error(res, 503, 'El ayudante del sistema no está en marcha'), true;
    if (esRaid) return await apiRaid(res, ruta, m, cuerpo || {}, exigir), true;
    const sm = ruta.match(/^\/api\/sistema\/discos\/([^/]+)\/smart$/);
    if (sm) {
      if (m !== 'GET') return error(res, 405, 'Método no permitido'), true;
      const d = DISCOS.find((x) => x.nombre === decodeURIComponent(sm[1]));
      if (!d) return error(res, 404, 'No existe ese disco'), true;
      await espera(300);
      return json(res, 200, SMART[d.nombre] || NO_SMART), true;
    }
    if (m !== 'POST') return error(res, 405, 'Método no permitido'), true;
    const c = cuerpo || {};
    if (ruta === '/api/sistema/discos/montar') {
      const [n, dd] = buscar(c.ruta);
      if (!n) return error(res, 404, 'No existe ese disco o partición'), true;
      if (typeof c.nombre !== 'string' || !/^[A-Za-z0-9_-]{1,40}$/.test(c.nombre)) return error(res, 400, 'El nombre solo puede tener letras, números, - y _ (hasta 40)'), true;
      if ((n.montajes || []).length) return error(res, 409, 'Ya está montado'), true;
      if (!n.fs) return error(res, 409, 'No tiene formato: formatéalo primero'), true;
      if (NO_MONTABLE.includes(n.fs)) return error(res, 409, 'Ese tipo no se puede montar'), true;
      const punto = BASE + '/' + c.nombre;
      for (const [x] of nodos()) if ((x.montajes || []).includes(punto)) return error(res, 409, 'La carpeta ' + punto + ' ya está ocupada'), true;
      const soloLectura = c.solo_lectura !== false, alArrancar = c.al_arrancar !== false;
      n.montajes = [punto, punto]; // como el núcleo real: lsblk lo lista dos veces
      if (n.tam_fs == null) { n.tam_fs = n.tam; n.usado = 0; n.libre = n.tam; }
      dd.tam_montado = (dd.tam_montado || 0) + n.tam_fs; dd.usado = (dd.usado || 0) + (n.usado || 0);
      return json(res, 200, { punto, solo_lectura: soloLectura, al_arrancar: alArrancar }), true;
    }
    if (ruta === '/api/sistema/discos/desmontar') {
      const punto = c.punto;
      let n = null, dd = null;
      for (const [x, y] of nodos()) if ((x.montajes || []).includes(punto)) { n = x; dd = y; }
      if (!n || typeof punto !== 'string' || !punto.startsWith(BASE + '/')) return error(res, 409, 'Solo se puede desmontar lo que montó Crewdeck'), true;
      if (n.en_uso) return error(res, 409, 'Está en uso: cierra lo que lo esté usando (un agente, una carpeta compartida…) y vuelve a intentarlo'), true;
      n.montajes = n.montajes.filter((x) => x !== punto);
      dd.tam_montado = Math.max(0, (dd.tam_montado || 0) - (n.tam_fs || 0)); dd.usado = Math.max(0, (dd.usado || 0) - (n.usado || 0));
      return json(res, 200, { punto }), true;
    }
    if (ruta === '/api/sistema/discos/formatear') {
      const [n, d] = buscar(c.ruta);
      if (!n) return error(res, 404, 'No existe ese disco o partición'), true;
      if (!FORMATOS.includes(c.fs)) return error(res, 400, 'Sistema de archivos no válido'), true;
      const etiqueta = c.etiqueta == null || c.etiqueta === '' ? null : String(c.etiqueta);
      if (etiqueta && !/^[A-Za-z0-9 _-]{1,16}$/.test(etiqueta)) return error(res, 400, 'La etiqueta solo puede tener letras, números, espacios, - y _ (hasta 16)'), true;
      if (c.confirmar !== n.nombre) return error(res, 400, 'Escribe el nombre exacto (' + n.nombre + ') para confirmar'), true;
      if (n.protegido || d.protegido || n.sistema || n.datos_crewdeck) return error(res, 409, 'Este disco está protegido: no se puede formatear desde el panel'), true;
      if (d.raid && typeof d.raid === 'string') return error(res, 409, 'Este disco es parte del RAID ' + d.raid + ': formatea el RAID, no el disco'), true;
      if (d.solo_lectura) return error(res, 409, 'El disco es de solo lectura (en tarjetas SD, revisa el seguro lateral)'), true;
      if (montados(n).length) return error(res, 409, 'Tiene algo montado: desmóntalo primero'), true;
      if (!exigir(c.contrasena)) return error(res, 403, 'La contraseña no es correcta'), true;
      await espera(1500);
      let rutaFinal = n.ruta;
      if (n === d && !RAIDS.includes(n)) {
        const nom = d.nombre + (/\d$/.test(d.nombre) ? 'p1' : '1');
        rutaFinal = '/dev/' + nom;
        d.fs = null; d.usado = 0; d.tam_montado = 0;
        d.particiones = [p({ nombre: nom, ruta: rutaFinal, tam: d.tam - 2 * 1024 ** 2, fs: c.fs, etiqueta, uuid: 'nuevo-' + nom })];
      } else {
        Object.assign(n, { fs: c.fs, etiqueta, hijos: [], usado: null, libre: null, tam_fs: null, uuid: 'nuevo-' + n.nombre });
      }
      return json(res, 200, { ruta: rutaFinal, fs: c.fs, etiqueta }), true;
    }
    return error(res, 404, 'No encontrado'), true;
  };
};
