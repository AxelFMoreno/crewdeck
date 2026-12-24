// Parte del complemento «Modelado 3D» de Crewdeck (AGPL-3.0). Usa 3dbuildllm (github.com/o-bin/3dbuildllm, MIT).
// modelo3d (dentro del contenedor): inspección de 3dbuildllm + vistas PNG + GLB + STL.
// uso: modelo3d.mjs <archivo.b3d> --salida <dir> [--mm-por-unidad 40 | --alto-mm N] [--sin-imagen]
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs'; import path from 'node:path';
import { createRequire } from 'node:module';
const { chromium } = createRequire('/usr/lib/node_modules/')('playwright');

const args = process.argv.slice(2);
const opt = (k, d) => { const i = args.indexOf(k); return i >= 0 ? args[i + 1] : d; };
const archivo = args.find((a, i) => !a.startsWith('--') && !['--salida', '--mm-por-unidad', '--alto-mm'].includes(args[i - 1]));
if (!archivo || !fs.existsSync(archivo)) { console.error('uso: modelo3d <archivo.b3d> [--alto-mm N | --mm-por-unidad N] [--sin-imagen]'); process.exit(2); }
const salida = opt('--salida', path.dirname(archivo)), base = path.basename(archivo).replace(/\.b3d$/i, '');
const ruta = (ext) => path.join(salida, base + ext);
const RAIZ = '/opt/3dbuildllm', VN = path.join(RAIZ, 'node_modules/.bin/vite-node');
process.chdir(RAIZ);

// 1) Inspección (errores, avisos, contratos verify_*/assert)
const ins = spawnSync(VN, ['scripts/inspect.ts', archivo], { encoding: 'utf8' });
const informe = (ins.stdout + ins.stderr).replace(/^file: .*\n/, '').trim();
fs.writeFileSync(ruta('.informe.txt'), informe + '\n');
console.log(informe);
if (!/^ok$/m.test(informe)) { console.log('\nRESULTADO: error en el .b3d (no se generaron archivos)'); process.exit(1); }

// 2) STL para imprimir
const stl = spawnSync(VN, ['scripts/stl.ts', archivo, ruta('.stl'), opt('--mm-por-unidad', '40'), opt('--alto-mm', '')], { encoding: 'utf8' });
console.log('\n' + (stl.stdout + stl.stderr).trim());

// 3) Vistas (frente y atrás) y GLB con la app web
if (!args.includes('--sin-imagen')) {
  const srv = spawn(path.join(RAIZ, 'node_modules/.bin/vite'), ['preview', '--port', '4173', '--strictPort', '--host', '127.0.0.1'], { stdio: 'ignore', detached: true });
  try {
    for (let i = 0; i < 50; i++) { try { if ((await fetch('http://127.0.0.1:4173/')).ok) break; } catch {} await new Promise((r) => setTimeout(r, 200)); }
    const b = await chromium.launch({ args: ['--use-gl=angle', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'] });
    const p = await b.newPage({ viewport: { width: 1300, height: 800 }, acceptDownloads: true });
    const errores = []; p.on('pageerror', (e) => errores.push(e.message));
    await p.goto('http://127.0.0.1:4173/'); await p.waitForSelector('#code');
    const antes = await p.textContent('#status');
    await p.fill('#code', fs.readFileSync(archivo, 'utf8'));
    await p.locator('#code').dispatchEvent('input');
    await p.waitForFunction((a) => { const t = document.querySelector('#status').textContent; return t !== a && /tris|error/i.test(t); }, antes, { timeout: 120000 }).catch(() => {});
    await p.waitForTimeout(1500);
    const vp = p.locator('#viewport-pane');
    await vp.screenshot({ path: '/tmp/frente.png' });
    const c = await p.locator('#canvas').boundingBox();   // arrastrar media altura = 180° con OrbitControls
    await p.mouse.move(c.x + c.width / 2 - c.height / 4, c.y + c.height / 2); await p.mouse.down();
    for (let i = 1; i <= 20; i++) await p.mouse.move(c.x + c.width / 2 - c.height / 4 + (c.height / 2) * i / 20, c.y + c.height / 2);
    await p.mouse.up(); await p.waitForTimeout(800);
    await vp.screenshot({ path: '/tmp/atras.png' });
    spawnSync('convert', ['/tmp/frente.png', '/tmp/atras.png', '+append', '-resize', '1400x>', ruta('.png')]);
    const [d] = await Promise.all([p.waitForEvent('download', { timeout: 60000 }), p.click('#export')]);
    await d.saveAs(ruta('.glb'));
    console.log(`Vistas: ${base}.png (frente | atrás) · GLB: ${(fs.statSync(ruta('.glb')).size / 1024).toFixed(0)} KB`);
    if (errores.length) console.log('Errores de la página:', errores.join(' | '));
    await b.close();
  } finally { try { process.kill(-srv.pid); } catch {} }
}
const fallos = /contracts: \d+ passed, (\d+) failed/.exec(informe)?.[1];
const avisos = /warnings:\n((?:\s+- .*\n?)+)/.exec(informe + '\n');
console.log(`\nRESULTADO: ${fallos && fallos !== '0' ? `${fallos} contrato(s) fallaron` : 'contratos bien'}${avisos ? ' · con avisos' : ' · sin avisos'}`);
process.exit(fallos && fallos !== '0' ? 3 : 0);
