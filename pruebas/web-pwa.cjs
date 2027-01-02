// PWA y Web Push (ene-2027): el ajuste pide los tres dominios; el panel instalable lleva manifest y service worker;
// instalada, sugiere activar las notificaciones; Crewdeck Chat en el teléfono es solo el chat (sin puertas al panel).
// En la caja: NODE_PATH=$(npm root -g) SALIDA=/salida/crewdeck-web node crewdeck/pruebas/web-pwa.cjs
const { chromium, devices } = require('playwright');
const { spawn } = require('child_process');
const path = require('path'), fs = require('fs');
const SAL = process.env.SALIDA || '/salida/crewdeck-web';
const falsa = (puerto, extra) => new Promise((ok) => {
  const p = spawn('node', [path.join(__dirname, 'api-falsa.js'), '--puerto', String(puerto), '--listo', '--usuarios', ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  p.stdout.on('data', () => ok(p)); setTimeout(() => ok(p), 1500);
});
let fallos = 0;
const ok = (c, t) => { if (!c) fallos++; console.log((c ? '  bien · ' : '  MAL  · ') + t); };
// Como una app instalada en iPhone (navigator.standalone) o con display-mode standalone.
// Chromium sin pantalla empieza con el permiso «denied»: como un teléfono que aún no decidió («default»).
const INSTALADA = () => {
  Object.defineProperty(navigator, 'standalone', { get: () => true });
  let permiso = 'default';
  Object.defineProperty(Notification, 'permission', { get: () => permiso });
  Notification.requestPermission = async () => { permiso = 'granted'; return permiso; };
};

(async () => {
  fs.mkdirSync(SAL, { recursive: true });
  const ss = await Promise.all([falsa(8961, ['--tunel']), falsa(8962, ['--tunel-pwa']), falsa(8963, ['--tunel-pwa', '--pwa'])]);
  const b = await chromium.launch(), errores = [], PC = { viewport: { width: 1280, height: 900 } }, MOVIL = devices['Pixel 7'];
  const abrir = async (puerto, opc, ruta, antes) => {
    const c = await b.newContext(opc), p = await c.newPage(), u = 'http://localhost:' + puerto;
    if (antes) await c.addInitScript(antes);
    p.on('pageerror', (e) => errores.push(e.message));
    await p.request.post(u + '/api/sesion', { data: { usuario: 'admin', contrasena: 'prueba1234' } });
    await p.goto(u + ruta);
    return { c, p, u };
  };
  try {
    console.log('— Ajuste: faltan dominios');
    let { c, p } = await abrir(8961, PC, '/#/ajustes/fuera');
    await p.waitForSelector('[data-af-pwa]');
    ok(await p.locator('[data-af-pwa]').isDisabled(), 'sin el dominio del chat no se puede activar');
    ok((await p.locator('.af-pwa').innerText()).includes('Falta el de Crewdeck Chat'), 'dice qué dominio falta');
    await p.locator('.af-pwa').scrollIntoViewIfNeeded(); await p.screenshot({ path: `${SAL}/300-pwa-faltan-pc.png` }); await c.close();

    console.log('— Ajuste: activar con los tres dominios');
    ({ c, p } = await abrir(8962, MOVIL, '/#/ajustes/fuera'));
    await p.waitForSelector('[data-af-pwa]');
    ok(!await p.locator('[data-af-pwa]').isDisabled() && !await p.locator('[data-af-pwa]').isChecked(), 'con los tres dominios se puede activar');
    await p.locator('.af-pwa .eq-interruptor').click(); await p.waitForTimeout(500);
    ok(await p.locator('[data-af-pwa]').isChecked(), 'activada');
    await p.click('.af-pwa summary'); await p.waitForTimeout(200);
    const pasos = await p.locator('.af-pwa-pasos').innerText();
    ok(pasos.includes('https://crewdeck.midominio.com') && pasos.includes('https://chat.midominio.com/chat') && /Añadir a pantalla de inicio/.test(pasos), 'explica cómo instalar el panel y el chat');
    await p.locator('.af-pwa').scrollIntoViewIfNeeded(); await p.screenshot({ path: `${SAL}/301-pwa-activa-movil.png` });
    await p.locator('.af-pwa .eq-interruptor').click(); await p.waitForTimeout(400);
    ok(!await p.locator('[data-af-pwa]').isChecked(), 'y se desactiva'); await c.close();

    console.log('— Panel instalable');
    ({ c, p } = await abrir(8963, MOVIL, '/#/inicio', INSTALADA));
    await p.waitForSelector('.pwa-sugerir', { timeout: 8000 }).catch(() => {});
    ok(await p.locator('link[rel=manifest][href="/crewdeck.webmanifest"]').count() === 1, 'la página enlaza su manifest');
    ok(await p.evaluate(async () => !!(await navigator.serviceWorker.getRegistration('/'))), 'registra su service worker');
    const m = await (await p.request.get('http://localhost:8963/crewdeck.webmanifest')).json();
    ok(m.display === 'standalone' && m.icons.some((i) => i.purpose === 'maskable'), 'manifest instalable (standalone, icono maskable)');
    ok(await p.locator('.pwa-sugerir').isVisible(), 'instalada: sugiere activar las notificaciones');
    const caja = await p.locator('.pwa-sugerir').boundingBox(), menu = await p.locator('nav.abajo').boundingBox();
    ok(caja && menu && caja.y + caja.height <= menu.y + 1, 'la sugerencia no tapa el menú de abajo');
    await p.waitForTimeout(500); await p.screenshot({ path: `${SAL}/302-pwa-sugerir-panel-movil.png` });
    await p.click('[data-pwa=luego]'); await p.waitForTimeout(200);
    ok(!await p.locator('.pwa-sugerir').count(), '«Ahora no» la cierra');
    await p.reload(); await p.waitForTimeout(1500);
    ok(!await p.locator('.pwa-sugerir').count(), 'y no vuelve a salir en unos días'); await c.close();

    console.log('— Panel en el navegador (no instalado): no sugiere');
    ({ c, p } = await abrir(8963, MOVIL, '/#/inicio'));
    await p.waitForTimeout(1800);
    ok(!await p.locator('.pwa-sugerir').count(), 'en el navegador no molesta'); await c.close();

    console.log('— Activar desde la sugerencia');
    ({ c, p } = await abrir(8963, MOVIL, '/#/inicio', INSTALADA));
    await c.grantPermissions(['notifications'], { origin: 'http://localhost:8963' });
    await p.waitForSelector('.pwa-sugerir', { timeout: 8000 }).catch(() => {});
    if (await p.locator('.pwa-sugerir').count()) {
      await p.click('[data-pwa=si]'); await p.waitForTimeout(2500);
      ok(!await p.locator('.pwa-sugerir').count(), '«Activar» pide permiso, suscribe y se cierra');
      const subs = await (await p.request.get('http://localhost:8963/api/_prueba/push')).json();
      const txt = await p.locator('#av-pila, .aviso, [role=status]').allInnerTexts().catch(() => []);
      ok(subs.length === 1 || /no admite|No se pudieron/.test(txt.join(' ')), `suscripción guardada (${subs.length}) o aviso claro si el navegador no tiene servicio de push`);
    } else ok(false, 'sugerencia para activar');
    await c.close();

    console.log('— Crewdeck Chat en el teléfono: solo el chat');
    ({ c, p } = await abrir(8963, MOVIL, '/chat', INSTALADA));
    await p.waitForSelector('.ch-tarj, .ch-vacio, #btn-yo', { timeout: 8000 }); await p.waitForTimeout(1200);
    const visibles = async () => p.$$eval('a, button', (xs) => xs.filter((x) => x.offsetParent && /Abrir el panel/.test(x.textContent)).length);
    ok(await visibles() === 0, 'la cabecera no lleva al panel');
    ok(await p.locator('.pwa-sugerir').isVisible(), 'también sugiere las notificaciones');
    await p.screenshot({ path: `${SAL}/303-pwa-chat-movil.png` });
    await p.click('[data-pwa=luego]');
    if (await p.locator('#btn-cajon').count()) { await p.click('#btn-cajon'); await p.waitForTimeout(300); ok(await visibles() === 0, 'el menú lateral tampoco'); await p.screenshot({ path: `${SAL}/304-pwa-chat-cajon-movil.png` }); await p.keyboard.press('Escape'); }
    await p.click('#btn-yo'); await p.waitForTimeout(300);
    ok(await visibles() === 0, 'ni el menú de la cuenta'); await c.close();

    console.log('— Crewdeck Chat en el escritorio: el enlace al panel sigue');
    ({ c, p } = await abrir(8963, PC, '/chat'));
    await p.waitForSelector('#btn-yo'); await p.waitForTimeout(1200); await p.click('#btn-yo'); await p.waitForTimeout(300);
    ok(await p.$$eval('a', (xs) => xs.filter((x) => x.offsetParent && /Abrir el panel/.test(x.textContent)).length) > 0, 'en el escritorio sí se puede abrir el panel'); await c.close();
  } finally {
    ok(!errores.length, 'sin errores de JavaScript' + (errores.length ? ': ' + errores.join(' | ') : ''));
    console.log(fallos ? `FALLOS: ${fallos}` : 'TODO BIEN');
    await b.close(); ss.forEach((s) => s.kill());
  }
})().catch((e) => { console.error(e); process.exit(1); });
