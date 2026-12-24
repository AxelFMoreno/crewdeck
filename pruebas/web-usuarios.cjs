// Capturas de usuarios (S4d), salas para miembros (S4g) y «Mi carpeta» (S4h) con la API falsa.
// En la caja: NODE_PATH=$(npm root -g) node pruebas/web-usuarios.cjs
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
  const s = await falsa(8790, ['--listo', '--usuarios']);
  const U = 'http://localhost:8790';
  const b = await chromium.launch(), errores = [];
  const nueva = async (usuario, opc) => {
    const c = await b.newContext(opc), p = await c.newPage();
    p.on('pageerror', (e) => errores.push(e.message));
    p.on('console', (m) => { if (m.type() === 'error' && !/40[0-9]|503/.test(m.text())) errores.push('consola: ' + m.text()); });
    await p.request.post(U + '/api/sesion', { data: { usuario, contrasena: 'prueba1234' } });
    return [c, p];
  };
  const PC = { viewport: { width: 1280, height: 860 } };

  // Administrador, PC
  let [c, p] = await nueva('admin', PC);
  await p.goto(U + '/#/ajustes'); await p.waitForSelector('.us-fila'); await p.waitForTimeout(400);
  await p.locator('#aj-usuarios').screenshot({ path: `${SAL}/71-usuarios-lista-pc.png` });
  await p.locator('.us-fila', { hasText: 'lucia' }).locator('[data-us-admin]').click();
  await p.waitForSelector('.us-capa'); await p.waitForTimeout(300);
  await p.screenshot({ path: `${SAL}/72-usuarios-administrar-pc.png` });
  await p.keyboard.press('Escape');
  await p.goto(U + '/#/chat'); await p.waitForSelector('.ch-tarj'); await p.waitForTimeout(300);
  await p.locator('.ch-tarj', { hasText: 'Casa' }).locator('[data-panel=editar]').click();
  await p.waitForSelector('[data-ch-miembros]'); await p.waitForTimeout(300);
  await p.screenshot({ path: `${SAL}/73-sala-miembros-pc.png`, fullPage: true });
  await p.goto(U + '/#/archivos'); await p.waitForSelector('[data-ar-fuente=personal]');
  await p.click('[data-ar-fuente=personal]'); await p.waitForSelector('p.dc-nota:has-text("Tu carpeta personal")'); await p.waitForTimeout(400);
  await p.screenshot({ path: `${SAL}/74-mi-carpeta-admin-pc.png` });
  await c.close();

  // Miembro, PC
  [c, p] = await nueva('lucia', PC);
  await p.goto(U + '/#/chat'); await p.waitForSelector('.ch-tarj'); await p.waitForTimeout(400);
  await p.screenshot({ path: `${SAL}/75-salas-miembro-pc.png` });
  await p.goto(U + '/#/archivos'); await p.waitForSelector('p.dc-nota:has-text("Tu carpeta personal")'); await p.waitForTimeout(400);
  await p.screenshot({ path: `${SAL}/76-mi-carpeta-miembro-pc.png` });
  await c.close();

  // Miembro, móvil
  [c, p] = await nueva('lucia', { ...devices['Pixel 7'] });
  await p.goto(U + '/#/chat/2'); await p.waitForSelector('#ch-msgs > [data-id]'); await p.waitForTimeout(500);
  await p.screenshot({ path: `${SAL}/77-sala-miembro-movil.png` });
  await p.goto(U + '/#/archivos'); await p.waitForSelector('p.dc-nota:has-text("Tu carpeta personal")'); await p.waitForTimeout(400);
  await p.screenshot({ path: `${SAL}/78-mi-carpeta-miembro-movil.png` });
  await c.close();

  // Administrador, móvil
  [c, p] = await nueva('admin', { ...devices['Pixel 7'] });
  await p.goto(U + '/#/ajustes'); await p.waitForSelector('.us-fila'); await p.waitForTimeout(400);
  await p.locator('#aj-usuarios').screenshot({ path: `${SAL}/79-usuarios-lista-movil.png` });
  await c.close();

  console.log(errores.length ? 'ERRORES: ' + errores.join(' | ') : 'sin errores');
  await b.close(); s.kill();
})().catch((e) => { console.error(e); process.exit(1); });
