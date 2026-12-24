// Capturas de los complementos con herramienta (2026-12-24) con la API falsa: Complementos (con el buscador
// instalado y una búsqueda de prueba), la pestaña Docker de la ficha de un agente y «Agentes» de un contenedor.
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-herramientas.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
(async () => {
  const s = await falsa(8834, ['--listo', '--usuarios']);
  const b = await chromium.launch(), errores = [];
  const U = 'http://localhost:8834';
  const nueva = async (opc) => { const c = await b.newContext(opc), p = await c.newPage(); p.on('pageerror', (e) => errores.push(e.message)); await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } }); return [c, p]; };
  try {
    const [c, p] = await nueva({ viewport: { width: 1280, height: 1000 } });
    // El buscador instalado (la API falsa lo deja listo tras dos consultas).
    await p.request.post(U + '/api/complementos/buscador/instalar', { data: { equipo: 0, mi_contrasena: 'prueba1234' } });
    for (let i = 0; i < 3; i++) await p.request.get(U + '/api/complementos');
    await p.goto(U + '/#/ajustes/complementos'); await p.waitForSelector('[data-co=buscador] [data-co-buscar]');
    await p.fill('[data-co=buscador] [data-co-buscar] [name=q]', 'receta de pozole');
    await p.click('[data-co=buscador] [data-co-buscar] [type=submit]');
    await p.waitForSelector('.co-busq li');
    await p.locator('[data-co=buscador]').scrollIntoViewIfNeeded();
    await p.screenshot({ path: `${SAL}/h1-complementos-buscador.png` });
    await p.locator('[data-co=modelado]').scrollIntoViewIfNeeded();
    await p.click('[data-co=modelado] [data-co-acc=abrir]'); await p.waitForTimeout(300);
    await p.screenshot({ path: `${SAL}/h2-complementos-modelado.png` });
    console.log('complementos:', await p.locator('#aj-comp .co-c').count(), 'tarjetas');

    await p.goto(U + '/#/agentes'); await p.waitForSelector('article.ag [data-acc=ficha]');
    await p.locator('article.ag [data-acc=ficha]').first().click();
    await p.click('.ag-ficha [data-fp=docker]'); await p.waitForSelector('form[data-form=docker-ag] input[name=nivel]');
    await p.check('form[data-form=docker-ag] input[value=ver]');
    await p.locator('.ag-ficha').scrollIntoViewIfNeeded();
    await p.screenshot({ path: `${SAL}/h3-agente-docker.png` });
    await p.click('form[data-form=docker-ag] [type=submit]'); await p.waitForTimeout(400);
    console.log('aviso:', await p.locator('#aviso').textContent());

    const ct = await (await p.request.get(U + '/api/docker/contenedores')).json();
    const jf = ct.find((x) => x.nombre === 'jellyfin');
    await p.goto(U + '/#/docker/c/' + encodeURIComponent(jf.id)); await p.waitForSelector('#dk-ag form[data-dk-ag]');
    await p.locator('#dk-ag input[name=ag]').first().check();
    await p.fill('#dk-ag input[name=nota]', 'Películas y series de la casa');
    await p.click('#dk-ag [type=submit]'); await p.waitForTimeout(400);
    await p.locator('#dk-ag').scrollIntoViewIfNeeded();
    await p.screenshot({ path: `${SAL}/h4-docker-agentes.png` });
    console.log('aviso:', await p.locator('#aviso').textContent());
    await c.close();

    const [m, q] = await nueva(devices['Pixel 7']);
    await q.goto(U + '/#/docker/c/' + encodeURIComponent(jf.id)); await q.waitForSelector('#dk-ag form[data-dk-ag]');
    await q.locator('#dk-ag').scrollIntoViewIfNeeded();
    await q.screenshot({ path: `${SAL}/h5-docker-agentes-movil.png` });
    await m.close();
  } finally {
    console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
    await b.close(); s.kill();
  }
})();
