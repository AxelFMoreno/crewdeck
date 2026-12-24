// Capturas de la Tienda de apps (S5a/S5b/S5c) con la API falsa: vacía, agregar, catálogo, ficha, instalar, actualizar y tiendas.
// En la caja: NODE_PATH=$(npm root -g) node pruebas/web-tienda.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const fs = require('fs');
const SAL = process.env.SALIDA || process.env.SAL || '/salida/crewdeck-web';
fs.mkdirSync(SAL, { recursive: true });
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
(async () => {
  const s1 = await falsa(8792, ['--listo']);
  const s2 = await falsa(8793, ['--listo', '--tienda']);
  const s3 = await falsa(8794, ['--listo', '--tienda', '--oficial']);
  const b = await chromium.launch(), errores = [];
  const nueva = async (U, opc) => {
    const c = await b.newContext(opc), p = await c.newPage();
    p.on('pageerror', (e) => errores.push(e.message));
    p.on('console', (m) => { if (m.type() === 'error' && !/40[0-9]|41[0-9]|42[0-9]|50[0-9]/.test(m.text())) errores.push('consola: ' + m.text()); });
    await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
    return [c, p];
  };
  const PC = { viewport: { width: 1280, height: 860 } };

  // PC, sin tiendas: vacía → agregar la de CasaOS → catálogo → ficha → instalar
  let U = 'http://localhost:8792';
  let [c, p] = await nueva(U, PC);
  await p.goto(U + '/#/tienda'); await p.waitForSelector('.td .vacia'); await p.waitForTimeout(300);
  await p.screenshot({ path: `${SAL}/91-tienda-vacia-pc.png` });
  await p.click('[data-td=agregar]'); await p.waitForSelector('.td-capa');
  await p.fill('.td-capa [name=url]', 'https://github.com/IceWhaleTech/CasaOS-AppStore');
  await p.check('.td-capa [name=entiendo]');
  await p.screenshot({ path: `${SAL}/92-tienda-agregar-pc.png` });
  await p.click('.td-capa [type=submit]');
  await p.waitForSelector('.td-rejilla', { timeout: 10000 }); await p.waitForTimeout(600);
  await p.screenshot({ path: `${SAL}/93-tienda-catalogo-pc.png`, fullPage: true });
  await p.goto(U + '/#/tienda/app/1/HomeAssistant'); await p.waitForSelector('.td-ficha'); await p.waitForTimeout(300);
  await p.screenshot({ path: `${SAL}/94-tienda-ficha-riesgos-pc.png`, fullPage: true });
  await p.goto(U + '/#/tienda/app/1/Dashy'); await p.waitForSelector('.td-ficha');
  await p.click('[data-td=instalar]'); await p.waitForSelector('.td-capa'); await p.waitForTimeout(200);
  await p.screenshot({ path: `${SAL}/95-tienda-instalar-puerto-ocupado-pc.png` });
  await p.keyboard.press('Escape');
  await p.goto(U + '/#/tienda/app/1/Excalidraw'); await p.waitForSelector('.td-ficha');
  await p.click('[data-td=instalar]'); await p.waitForSelector('.td-capa');
  await p.click('.td-capa [type=submit]'); await p.waitForTimeout(600);
  await p.screenshot({ path: `${SAL}/96-tienda-instalando-pc.png` });
  await p.waitForSelector('.td-hecho', { timeout: 10000 }); await p.waitForTimeout(500);
  await p.screenshot({ path: `${SAL}/97-tienda-instalada-pc.png` });
  await p.click('.td-capa [data-td-dlg=cerrar]');
  await p.goto(U + '/#/tienda/tiendas'); await p.waitForSelector('.td-tiendas'); await p.waitForTimeout(300);
  await p.screenshot({ path: `${SAL}/98-tienda-tiendas-pc.png` });
  await c.close();

  // PC, con la tienda ya agregada y Jellyfin con actualización: actualizar → volver
  U = 'http://localhost:8793';
  [c, p] = await nueva(U, PC);
  await p.goto(U + '/#/tienda/app/1/Jellyfin'); await p.waitForSelector('.td-ficha'); await p.waitForTimeout(300);
  await p.screenshot({ path: `${SAL}/99-tienda-ficha-actualizacion-pc.png` });
  await p.click('[data-td=actualizar]'); await p.waitForSelector('.td-capa');
  await p.click('.td-capa [type=submit]');
  await p.waitForSelector('.td-capa .td-imagenes li', { timeout: 10000 }); await p.waitForTimeout(300);
  await p.screenshot({ path: `${SAL}/99b-tienda-actualizar-imagenes-pc.png` });
  await p.click('.td-capa [type=submit]');
  await p.waitForSelector('.id-capa form input[type=password]'); await p.fill('.id-capa form input[type=password]', 'prueba1234'); await p.click('.id-capa form [type=submit]');
  // Segunda auditoría: el portero de Docker pide además su propio código (la primera vez, con su QR).
  await p.waitForSelector('.id-capa [name=codigo_portero]', { state: 'visible', timeout: 10000 }); await p.waitForTimeout(300);
  await p.screenshot({ path: `${SAL}/99c-tienda-codigo-portero-pc.png` });
  const pw = await p.$('.id-capa form input[name=mi_contrasena]'); if (pw && await pw.isVisible() && !(await pw.inputValue())) await pw.fill('prueba1234');
  await p.fill('.id-capa [name=codigo_portero]', '246810'); await p.click('.id-capa form [type=submit]');
  await p.waitForSelector('.td-hecho', { timeout: 10000 }); await p.waitForTimeout(500);
  await p.screenshot({ path: `${SAL}/100-tienda-actualizada-pc.png` });
  await c.close();

  // S5c: tienda oficial y aviso en Inicio
  U = 'http://localhost:8794';
  [c, p] = await nueva(U, PC);
  await p.goto(U + '/#/inicio'); await p.waitForSelector('.ini-act'); await p.waitForTimeout(600);
  await p.screenshot({ path: `${SAL}/104-inicio-versiones-nuevas-pc.png` });
  await p.goto(U + '/#/tienda/tiendas'); await p.waitForSelector('.td-oficial'); await p.waitForTimeout(300);
  await p.screenshot({ path: `${SAL}/105-tienda-oficial-pc.png` });
  await p.click('.td-tienda [data-td=quitar-tienda]'); await p.waitForSelector('.td-capa'); await p.waitForTimeout(200);
  await p.screenshot({ path: `${SAL}/106-tienda-quitar-oficial-pc.png` });
  await p.click('.td-capa [type=submit]'); await p.waitForSelector('[data-td=oficial]'); await p.waitForTimeout(300);
  await p.screenshot({ path: `${SAL}/107-tienda-oficial-quitada-pc.png` });
  await c.close();
  [c, p] = await nueva(U, { ...devices['Pixel 7'] });
  await p.goto(U + '/#/inicio'); await p.waitForSelector('.ini-act'); await p.waitForTimeout(600);
  await p.screenshot({ path: `${SAL}/108-inicio-versiones-nuevas-movil.png` });
  await c.close();

  // Móvil
  U = 'http://localhost:8793';
  [c, p] = await nueva(U, { ...devices['Pixel 7'] });
  await p.goto(U + '/#/tienda'); await p.waitForSelector('.td-rejilla'); await p.waitForTimeout(500);
  await p.screenshot({ path: `${SAL}/101-tienda-catalogo-movil.png` });
  await p.goto(U + '/#/tienda/app/1/HomeAssistant'); await p.waitForSelector('.td-ficha'); await p.waitForTimeout(300);
  await p.screenshot({ path: `${SAL}/102-tienda-ficha-movil.png` });
  await p.goto(U + '/#/tienda/app/1/qBittorrent'); await p.waitForSelector('.td-ficha');
  await p.click('[data-td=instalar]'); await p.waitForSelector('.td-capa'); await p.waitForTimeout(200);
  await p.screenshot({ path: `${SAL}/103-tienda-instalar-movil.png` });
  await c.close();

  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); s1.kill(); s2.kill(); s3.kill();
})().catch((e) => { console.error(e); process.exit(1); });
