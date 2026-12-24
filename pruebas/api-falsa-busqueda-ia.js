/* API falsa del encargo 70: buscar por significado con la IA local.
   - GET|DELETE /api/busqueda-ia, POST /api/busqueda-ia/activar {servidor}, POST /api/busqueda-ia/carpetas {fuente, ruta},
     DELETE /api/busqueda-ia/carpetas/{id}, POST /api/busqueda-ia/repasar, GET /api/busqueda-ia/buscar?q=
   Al activar «baja» el modelo 2 s y «lee» 1 s. Lo que encuentra: con «pan», «elote» o «receta», una nota (si la ve)
   y un archivo de cada carpeta elegida; con otra cosa, nada. Los servidores son los de la IA local falsa (--ia). */
'use strict';
module.exports = ({ json, error, servidores }) => {
  const S = { activa: false, servidor: null, baja: 0, lee: 0, ultimo: null, docs: 0, carpetas: [], sig: 1 };
  const ahora = () => Math.floor(Date.now() / 1000);
  const listos = () => servidores().filter((s) => s.estado === 'lista').map((s) => ({ id: s.id, nombre: s.nombre }));
  function vista(yo) {
    const t = Date.now(), bajando = S.baja > t, leyendo = !bajando && S.lee > t;
    if (S.activa && !bajando && !leyendo && S.lee && !S.ultimo) { S.ultimo = ahora(); S.docs = 37; }
    const v = { activa: S.activa, modelo: 'granite-embedding:278m', servidor: S.servidor, servidor_nombre: S.activa ? (listos().find((s) => s.id === S.servidor) || {}).nombre || null : null,
      repaso: { fase: leyendo ? 'Leyendo 3 de 37…' : null, error: null, ultimo: S.ultimo, docs: S.docs, trozos: S.docs * 3 },
      carpetas: S.carpetas.filter((c) => c.usuario === yo.id).map((c) => ({ id: c.id, fuente: c.fuente, ruta: c.ruta, existe: true })) };
    if (yo.rol === 'administrador') { v.servidores = listos(); v.bajando = bajando ? { modelo: 'granite-embedding:278m', estado: 'bajando', fase: 'pulling', completado: 135, total: 274 } : null; }
    return v;
  }
  async function apiBusquedaIa(req, res, ruta, m, b, yo, q) {
    if (!ruta.startsWith('/api/busqueda-ia')) return false;
    const fin = (c, d) => (json(res, c, d), true), mal = (c, t) => (error(res, c, t), true);
    if (!yo) return mal(401, 'Inicia sesión.');
    if (yo.rol === 'invitado') return mal(403, 'Los invitados no usan la búsqueda por significado');
    const esAdmin = yo.rol === 'administrador';
    if (ruta === '/api/busqueda-ia' && m === 'GET') return fin(200, vista(yo));
    if (ruta === '/api/busqueda-ia/activar' && m === 'POST') {
      if (!esAdmin) return mal(403, 'Esto solo lo puede hacer un administrador');
      if (!listos().some((s) => s.id === (b || {}).servidor)) return mal(400, 'Ese servidor de IA local no existe o aún no está listo');
      Object.assign(S, { activa: true, servidor: b.servidor, baja: Date.now() + 2000, lee: Date.now() + 6500, ultimo: null });
      return fin(200, vista(yo));
    }
    if (ruta === '/api/busqueda-ia' && m === 'DELETE') {
      if (!esAdmin) return mal(403, 'Esto solo lo puede hacer un administrador');
      Object.assign(S, { activa: false, servidor: null, baja: 0, lee: 0, ultimo: null, docs: 0 });
      return fin(200, vista(yo));
    }
    if (ruta === '/api/busqueda-ia/carpetas' && m === 'POST') {
      const f = (b || {}).fuente, r = ((b || {}).ruta || '/').trim() || '/';
      if (f !== 'personal' && !esAdmin) return mal(403, 'Solo tienes acceso a tu carpeta personal');
      if (r.split('/').includes('..')) return mal(400, 'Ruta no válida');
      if (r === '/no-existe') return mal(404, 'Esa carpeta no existe');
      if (!S.carpetas.some((c) => c.usuario === yo.id && c.fuente === f && c.ruta === r)) S.carpetas.push({ id: S.sig++, usuario: yo.id, fuente: f, ruta: r });
      if (S.activa) S.lee = Date.now() + 1000;
      return fin(200, vista(yo));
    }
    let mm = /^\/api\/busqueda-ia\/carpetas\/(\d+)$/.exec(ruta);
    if (mm && m === 'DELETE') {
      const i = S.carpetas.findIndex((c) => c.id === Number(mm[1]) && c.usuario === yo.id);
      if (i < 0) return mal(404, 'Esa carpeta no está en tu búsqueda');
      S.carpetas.splice(i, 1);
      return fin(200, vista(yo));
    }
    if (ruta === '/api/busqueda-ia/repasar' && m === 'POST') {
      if (!S.activa) return mal(409, 'La búsqueda por significado no está activada');
      S.lee = Date.now() + 1000; S.ultimo = null;
      return fin(200, vista(yo));
    }
    if (ruta === '/api/busqueda-ia/buscar' && m === 'GET') {
      const t = (q.get('q') || '').trim();
      if (t.length < 2) return mal(400, 'Escribe qué buscas (de 2 a 500 caracteres)');
      if (!S.activa) return mal(409, 'La búsqueda por significado no está activada: un administrador la activa en Ajustes → IA local');
      if (!/pan|elote|receta/i.test(t)) return fin(200, { q: t, resultados: [] });
      const r = [{ tipo: 'nota', nota: 1, titulo: 'Receta del pan de elote', fragmento: 'Moler el elote con la leche, agregar los huevos y la mantequilla derretida…', puntaje: 0.83 }];
      S.carpetas.filter((c) => c.usuario === yo.id).forEach((c) => r.push({ tipo: 'archivo', fuente: c.fuente, carpeta: c.ruta, archivo: 'recetas.md', titulo: 'recetas.md', fragmento: 'Pan dulce de la abuela: harina, piloncillo y canela…', puntaje: 0.61 }));
      return fin(200, { q: t, resultados: r });
    }
    return mal(404, 'No existe');
  }
  return { apiBusquedaIa };
};
