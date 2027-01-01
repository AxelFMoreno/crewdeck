/* API falsa del modo blindado y el TPM (DISENO §6.1–6.3): /api/seguridad…
   Opciones: --seguridad-alerta     hay avisos graves sin revisar (banner rojo)
             --seguridad-bloqueado  el TPM no entregó la llave (modo bloqueado; desbloquea con las palabras que da
                                    GET /api/_prueba/seguridad)
             --seguridad-tpm        blindado y TPM ya activos
   Lo delicado pide la contraseña del administrador (403 con `pide`), como el núcleo. */
'use strict';
module.exports = ({ json, error, opcion, qr }) => {
  const ahora = () => Math.floor(Date.now() / 1000);
  const AVISO = [
    'Importante: si pierdes esta clave y la necesitas, tus secretos no se pueden recuperar.',
    'Crewdeck no guarda una copia, y nadie (ni nosotros ni ningún técnico) puede abrirlos sin ella.',
    'La necesitarás si cambias la placa madre, actualizas la BIOS, borras el TPM o mueves el disco a otro equipo.',
    'Si eso pasa y no tienes la clave: se pierden las contraseñas guardadas (equipos, SMB, Git, Telegram, nubes) y las cuentas vinculadas de los agentes. Tus archivos, carpetas y contenedores no se pierden, porque no están cifrados por esto.',
    'Para recuperarlo todo: restaura tu último respaldo cifrado de Crewdeck, con su propia contraseña. Perderás solo lo que cambió después de ese respaldo. Si tampoco tienes respaldo, tendrás que volver a escribir esas contraseñas y vincular otra vez las cuentas.',
    'Guarda esta clave en un lugar distinto del servidor: impresa, o en tu gestor de contraseñas.',
  ];
  const LISTA = ['abeja', 'ábaco', 'bodega', 'cabra', 'dátil', 'enano', 'faro', 'gajo', 'hueso', 'iglú', 'jabón', 'kilo', 'lápiz', 'mango', 'nube', 'ñandú', 'oasis', 'pájaro', 'queso', 'rana', 'sapo', 'tapa', 'uva', 'vaca', 'yate', 'zorro'];
  const sinTildes = (s) => String(s).normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase();
  const nuevas = () => Array.from({ length: 24 }, (_, i) => LISTA[(i * 7 + Math.floor(Math.random() * 26)) % LISTA.length]);
  const S = {
    blindado: opcion('seguridad-tpm'), tpm: opcion('seguridad-tpm') || opcion('seguridad-bloqueado'), bloqueado: opcion('seguridad-bloqueado'),
    palabras: nuevas(), prep: null, ev: [], sig: 1, clave_desde: ahora() - 5 * 86400,
    // Cuotas por agente en la bóveda: una bóveda de antes empieza sin ellas.
    cuotas: false, cuota_mb: 8,
  };
  const cuotas = () => (!(S.tpm || S.blindado) ? { disponible: false } : {
    disponible: true, activas: S.cuotas, mb: S.cuota_mb,
    agentes: S.cuotas ? [
      { agente: 1, nombre: 'Claude', usado: 24576, limite: S.cuota_mb * 1048576, archivos: 6 },
      { agente: 2, nombre: 'Gemini con un nombre bastante largo', usado: Math.round(S.cuota_mb * 1048576 * 0.93), limite: S.cuota_mb * 1048576, archivos: 41 },
    ].map((a) => (S.cuota_mb ? a : { ...a, limite: 0 })) : [],
  });
  const anotar = (tipo, texto, detalle, grave = true, hace = 0) => S.ev.unshift({ id: S.sig++, tipo, grave, texto, detalle: detalle || null, momento: ahora() - hace, ultima: ahora() - hace, veces: 1, revisado_por: null });
  if (opcion('seguridad-alerta')) {
    anotar('reinicio', 'El equipo se reinició o se apagó sin pasar por Crewdeck (alguien lo reinició por fuera, se fue la luz o se colgó)', null, true, 3600);
    anotar('sudo', 'prueba usó sudo (como root): /usr/bin/cat /var/lib/crewdeck/secretos/telegram', null, true, 400);
    const e = anotar('acceso_denegado', 'Se impidió abrir /var/lib/crewdeck/secretos/telegram: prueba (como root, con sudo o su) con /usr/bin/cat (pid 48211)', { ruta: '/var/lib/crewdeck/secretos/telegram', usuario: 'root', sesion: 'prueba', programa: '/usr/bin/cat', orden: 'cat /var/lib/crewdeck/secretos/telegram', pid: 48211 }, true, 60);
    S.ev[0].veces = 3;
  }
  if (S.bloqueado) anotar('tpm_negado', 'Al arrancar, el TPM no entregó la llave de los secretos: Crewdeck está bloqueado hasta que alguien escriba la clave de recuperación', null, true, 120);
  const sinRevisar = () => S.ev.filter((x) => x.grave && !x.revisado_por);
  const yo = (u) => (u && u.rol === 'administrador'
    ? { bloqueado: S.bloqueado, sin_revisar: sinRevisar().length, ultimo: (sinRevisar()[0] || {}).texto || null }
    : { bloqueado: S.bloqueado });
  const estado = () => ({
    ayudante: true, bloqueado: S.bloqueado, sin_revisar: sinRevisar().length, servidor: 'crewdeck-casa', aviso_tpm: AVISO,
    blindado: { activo: S.blindado, guardia: S.blindado, diario: S.blindado, marca_boveda: S.blindado, marcas: S.blindado ? 89 : 0, denegadas: S.blindado ? 3 : 0, ptrace_scope: S.blindado ? 3 : 1 },
    boveda: { tipo: S.tpm ? 'luks' : S.blindado ? 'ext4' : 'carpeta', montada: !S.bloqueado && (S.tpm || S.blindado), tpm: S.tpm, tpm_disponible: true, clave_desde: S.tpm ? S.clave_desde : null, cuotas: cuotas() },
    respaldo: { reciente: false, ultimo: ahora() - 40 * 86400 },
  });
  async function apiSeguridad(req, res, ruta, m, b, u, clave) {
    if (ruta === '/api/_prueba/seguridad') return json(res, 200, { palabras: S.palabras }), true;
    if (!ruta.startsWith('/api/seguridad')) return false;
    if (!u) return error(res, 401, 'Inicia sesión.'), true;
    if (ruta === '/api/seguridad/estado') return json(res, 200, { bloqueado: S.bloqueado }), true;
    if (u.rol !== 'administrador') return error(res, 403, 'Solo un administrador puede ver esto.'), true;
    b = b || {};
    const pedir = () => {
      if (!b.mi_contrasena && !b.contrasena) { json(res, 403, { error: 'Para esto vuelve a escribir tu contraseña de Crewdeck', pide: 'contrasena' }); return false; }
      if (!clave(b.mi_contrasena || b.contrasena)) { error(res, 403, 'La contraseña no es correcta'); return false; }
      return true;
    };
    if (m === 'GET' && ruta === '/api/seguridad') return json(res, 200, estado()), true;
    if (m === 'GET' && ruta === '/api/seguridad/eventos') return json(res, 200, { eventos: S.ev.slice(0, 30) }), true;
    if (m !== 'POST') return error(res, 405, 'Método no permitido'), true;
    if (ruta === '/api/seguridad/revisado') { sinRevisar().forEach((x) => { x.revisado_por = u.usuario; }); return json(res, 200, { ok: true }), true; }
    if (ruta === '/api/seguridad/blindado') {
      if (!pedir()) return true;
      S.blindado = !!b.activo;
      anotar(S.blindado ? 'blindado' : 'blindado_apagado', S.blindado ? `Se activó el modo blindado (lo activó ${u.usuario})` : `Se desactivó el modo blindado (web, con la contraseña de ${u.usuario})`, null, !S.blindado);
      return json(res, 200, estado().blindado), true;
    }
    if (ruta === '/api/seguridad/cuotas') {
      if (!pedir()) return true;
      if (!(S.tpm || S.blindado)) return error(res, 400, 'Las cuotas por agente necesitan la bóveda en su propio sistema de archivos: activa antes el modo blindado o el TPM'), true;
      const mb = Number(b.mb);
      if (!Number.isInteger(mb) || mb < 0 || mb > 100) return error(res, 400, 'La cuota máxima es de 100 MB por agente'), true;
      S.cuotas = true; S.cuota_mb = mb;
      anotar('cuotas', `${u.usuario} puso la cuota de la bóveda en ${mb ? mb + ' MB' : 'sin límite'} por agente (2 cuenta(s))`, null, false);
      return json(res, 200, { activas: true, mb, cuentas: 2, rehecha: false }), true;
    }
    if (ruta === '/api/seguridad/tpm/preparar') {
      if (!pedir()) return true;
      const pos = []; while (pos.length < 3) { const n = 1 + Math.floor(Math.random() * 24); if (!pos.includes(n)) pos.push(n); }
      S.prep = { id: 'p' + Date.now(), modo: b.modo || 'activar', palabras: nuevas(), confirmar: pos.sort((x, y) => x - y) };
      return json(res, 200, { ...S.prep, qr: qr(S.prep.palabras.join(' ')), servidor: 'crewdeck-casa', aviso_tpm: AVISO, fecha: ahora() }), true;
    }
    if (ruta === '/api/seguridad/tpm/confirmar') {
      const p = S.prep;
      if (!p || p.id !== b.id) return error(res, 400, 'Esa preparación caducó o no existe: empieza otra vez'), true;
      for (const n of p.confirmar) if (sinTildes((b.respuestas || {})[String(n)] || '') !== sinTildes(p.palabras[n - 1])) return error(res, 400, `La palabra ${n} no coincide: revisa lo que apuntaste`), true;
      S.palabras = p.palabras; S.prep = null; S.tpm = true; S.clave_desde = ahora();
      anotar(p.modo === 'regenerar' ? 'clave_regenerada' : 'tpm_activado', p.modo === 'regenerar' ? `${u.usuario} confirmó la clave de recuperación del TPM` : `Se activó el TPM para los secretos (lo activó ${u.usuario})`, null, p.modo === 'regenerar');
      return json(res, 200, estado().boveda), true;
    }
    if (ruta === '/api/seguridad/tpm/desactivar') {
      if (!pedir()) return true;
      S.tpm = false; anotar('tpm_desactivado', `Se desactivó el TPM de los secretos (lo desactivó ${u.usuario})`);
      return json(res, 200, estado().boveda), true;
    }
    if (ruta === '/api/seguridad/desbloquear') {
      const dadas = String(b.palabras || '').trim().split(/\s+/).filter(Boolean);
      if (dadas.length !== 24) return error(res, 400, `La clave tiene 24 palabras y escribiste ${dadas.length}`), true;
      if (dadas.some((w, i) => sinTildes(w) !== sinTildes(S.palabras[i]))) return error(res, 403, 'Esa no es la clave de recuperación de este servidor (o ya se cambió por otra)'), true;
      S.bloqueado = false; anotar('desbloqueada', 'Se abrieron los secretos con la clave de recuperación y se volvieron a sellar con el TPM de este equipo', null, false);
      return json(res, 200, { ok: true }), true;
    }
    if (ruta === '/api/seguridad/descartar') {
      if (!pedir()) return true;
      S.bloqueado = false; S.tpm = false; anotar('boveda_descartada', `Se descartaron los secretos cifrados sin la clave de recuperación (lo hizo ${u.usuario}): hay que restaurar un respaldo o volver a escribirlos`);
      return json(res, 200, estado().boveda), true;
    }
    return error(res, 404, 'No existe'), true;
  }
  return { apiSeguridad, yo };
};
