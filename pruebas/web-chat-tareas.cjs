// Lista de tareas del agente en la tarjeta «está trabajando» del Chat (idea de WaveMascot, ene-2027).
// En la caja: NODE_PATH=$(npm root -g) node crewdeck/pruebas/web-chat-tareas.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
(async () => {
  let fallos = 0;
  const ok = (c, t) => { if (!c) fallos++; console.log((c ? '  bien · ' : '  MAL  · ') + t); };
  const b = await chromium.launch();
  for (const [nombre, disp, puerto] of [['escritorio', { viewport: { width: 1280, height: 900 } }, 8835], ['movil', devices['Pixel 7'], 8836]]) {
    console.log('— ' + nombre);
    const s = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), '--listo', '--usuarios'], { stdio: 'ignore', env: { ...process.env, ECO_TAREAS_MS: '2500' } });
    await new Promise((r) => setTimeout(r, 1500));
    const c = await b.newContext(disp), p = await c.newPage(), errores = [];
    p.on('pageerror', (e) => errores.push(e.message));
    try {
      const U = `http://localhost:${puerto}`;
      await p.request.post(U + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
      await p.goto(U + '/#/chat/2'); await p.waitForSelector('#ch-texto'); await p.waitForTimeout(800);
      await p.fill('#ch-texto', '!tareas'); await p.click('#ch-enviar');
      await p.waitForSelector('.ch-trabajo .ch-tareas li', { timeout: 15000 });
      ok(await p.locator('.ch-tareas li').count() === 4, 'cuatro tareas');
      await p.waitForSelector('.ch-tareas li.t-hecha', { timeout: 6000 });
      await p.waitForFunction(() => document.querySelectorAll('.ch-tareas li.t-hecha').length === 2, null, { timeout: 8000 });
      ok(/2 de 4 tareas/.test(await p.locator('.ch-tareas-n').textContent()), 'cuenta «2 de 4 tareas»');
      ok(await p.locator('.ch-tareas li.t-haciendo').count() === 1 && /Arreglando/.test(await p.locator('.ch-tareas li.t-haciendo').textContent()), 'una en curso');
      ok(/Edit: \/etc\/web/.test(await p.locator('.ch-trabajo-ahora').textContent()), 'y la herramienta en uso sigue a la vista');
      ok(await p.locator('.ch-trabajo-barra.fija[aria-valuenow="2"]').count() === 1, 'barra de avance fija');
      await p.locator('.ch-trabajo').screenshot({ path: `${SAL}/94-chat-tareas-${nombre}.png` });
      await p.waitForSelector('.ch-trabajo', { state: 'detached', timeout: 10000 });
      ok(true, 'al responder, la tarjeta se va');
    } catch (e) { fallos++; console.log('  MAL  · ' + e.message.split('\n')[0]); }
    ok(!errores.length, 'sin errores de JavaScript ' + errores.join(' | '));
    await c.close(); s.kill();
  }
  await b.close();
  console.log(fallos ? `${fallos} fallos` : 'TODO BIEN');
  process.exit(fallos ? 1 : 0);
})();
