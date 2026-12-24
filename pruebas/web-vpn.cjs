// Capturas del encargo 38 (fase 5, X3): VPN en Red (apagada, encendida, añadir, QR, cambiar, quitar y móvil).
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node pruebas/web-vpn.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
(async () => {
  const s = await falsa(8851, ['--listo', '--usuarios', '--vpn']), s2 = await falsa(8852, ['--listo', '--usuarios']);
  const b = await chromium.launch(), errores = [];
  const nueva = async (U, opc) => { const c = await b.newContext(opc), p = await c.newPage(); p.on('pageerror', (e) => errores.push(e.message)); p.on('dialog', (d) => d.accept()); await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } }); return [c, p]; };
  const U = 'http://localhost:8851', U2 = 'http://localhost:8852', pc = { viewport: { width: 1280, height: 900 } };
  const foto = async (p, n, t = 350) => { await p.waitForTimeout(t); const d = await p.evaluate(() => document.documentElement.scrollWidth - innerWidth); if (d > 0) errores.push(`${n}: se sale ${d}px`); await p.screenshot({ path: `${SAL}/${n}.png` }); };
  const red = async (p, u, sel) => { await p.goto(u + '/#/red'); await p.waitForSelector(sel); await p.evaluate(() => document.querySelector('#rd-vpn').scrollIntoView()); };
  let [c, p] = await nueva(U2, pc);
  await red(p, U2, '[data-vp-form=activar]'); await p.click('[data-vp=detectar]'); await p.waitForFunction(() => document.querySelector('#vp-dir').value);
  await foto(p, '180-vpn-apagada-pc'); await c.close();
  [c, p] = await nueva(U, pc);
  await red(p, U, '.vp-lista li'); await foto(p, '181-vpn-encendida-pc');
  await p.click('[data-vp=cambiar]'); await foto(p, '182-vpn-cambiar-pc');
  await p.click('[data-vp=nuevo]'); await p.fill('#vp-f-nuevo [name=nombre]', 'Celular de prueba largo'); await foto(p, '183-vpn-anadir-pc');
  await p.click('#vp-f-nuevo [type=submit]'); await p.waitForSelector('.vp-qr img'); await foto(p, '184-vpn-qr-pc');
  const [baja] = await Promise.all([p.waitForEvent('download'), p.click('[data-vp-dlg=descargar]')]); console.log('descarga:', baja.suggestedFilename());
  await p.click('[data-vp-dlg=listo]'); await p.click('.vp-lista li:nth-child(3) [data-vp=quitar]'); await p.locator('.vp-conf').scrollIntoViewIfNeeded(); await foto(p, '185-vpn-quitar-pc');
  await c.close();
  [c, p] = await nueva(U, devices['Pixel 7']);
  await red(p, U, '.vp-lista li'); await foto(p, '186-vpn-movil');
  await p.locator('.vp-lista').evaluate((x) => x.scrollIntoView()); await foto(p, '187-vpn-lista-movil');
  await p.click('[data-vp=nuevo]'); await p.fill('#vp-f-nuevo [name=nombre]', 'Teléfono'); await p.click('#vp-f-nuevo [type=submit]'); await p.waitForSelector('.vp-qr img'); await foto(p, '188-vpn-qr-movil');
  await c.close();
  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); s.kill(); s2.kill();
})().catch((e) => { console.error(e); process.exit(1); });
