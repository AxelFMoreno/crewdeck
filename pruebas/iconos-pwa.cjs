// Dibuja los PNG del panel instalable (PWA) a partir de web/iconos/crewdeck.svg (se corre una vez en la caja).
//   NODE_PATH=$(npm root -g) node crewdeck/pruebas/iconos-pwa.cjs
const { chromium } = require('playwright'); const fs = require('fs'), path = require('path');
const dir = path.join(__dirname, '..', 'web', 'iconos'), svg = fs.readFileSync(path.join(dir, 'crewdeck.svg'), 'utf8');
(async () => {
  const b = await chromium.launch(), p = await b.newPage();
  // Cuadrado sin esquinas redondas (iOS y Android ponen su máscara); maskable con margen de seguridad (80 %).
  const lleno = svg.replace('rx="14"', 'rx="0"');
  const casos = [['crewdeck-180.png', 180, lleno, 1], ['crewdeck-192.png', 192, svg, 1], ['crewdeck-512.png', 512, svg, 1], ['crewdeck-maskable.png', 512, lleno.replace(/<rect width="64" height="64" rx="0" fill="#1f1e1d"\/>/, ''), 0.72]];
  for (const [n, t, s, esc] of casos) {
    await p.setViewportSize({ width: t, height: t });
    await p.setContent(`<html><body style="margin:0;background:${esc < 1 ? '#1f1e1d' : 'transparent'};display:grid;place-items:center;width:${t}px;height:${t}px">${s.replace('<svg ', `<svg width="${Math.round(t * esc)}" height="${Math.round(t * esc)}" `)}</body></html>`);
    await p.screenshot({ path: path.join(dir, n), omitBackground: esc === 1 && n !== 'crewdeck-180.png' });
    console.log(n);
  }
  await b.close();
})();
