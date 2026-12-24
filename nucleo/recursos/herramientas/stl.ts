// Parte del complemento «Modelado 3D» de Crewdeck (AGPL-3.0). Usa 3dbuildllm (github.com/o-bin/3dbuildllm, MIT).
/** STL binario para imprimir: interpreta el .b3d, junta todas las mallas en coordenadas del mundo,
 *  pasa de Y arriba (Three.js) a Z arriba (laminadores), apoya en z=0, centra en X/Y y escala a milímetros.
 *  uso: vite-node scripts/stl.ts <archivo.b3d> <salida.stl> <mmPorUnidad> [altoMm] */
import { readFileSync, writeFileSync } from 'node:fs';
import * as THREE from 'three';
import { interpret, type SceneNode } from '../src/dsl/interpreter';

const [archivo, salida, mmU = '40', altoMm = ''] = process.argv.slice(2);
const r = interpret(readFileSync(archivo, 'utf8'));
const v: number[] = [];
function recorrer(n: SceneNode, padre: THREE.Matrix4): void {
  const m = padre.clone().multiply(n.matrix);
  if (n.kind === 'mesh') {
    let g = n.geometry.clone().applyMatrix4(m);
    if (g.index) g = g.toNonIndexed();
    const p = g.getAttribute('position'), voltear = m.determinant() < 0;
    for (let i = 0; i + 2 < p.count; i += 3) {
      const orden = voltear ? [0, 2, 1] : [0, 1, 2];
      for (const k of orden) v.push(p.getX(i + k), -p.getZ(i + k), p.getY(i + k));   // Y arriba → Z arriba
    }
  } else for (const c of n.children) recorrer(c, m);
}
for (const n of r.nodes) recorrer(n, new THREE.Matrix4());
if (!v.length) { console.log('STL: la escena no tiene mallas'); process.exit(1); }
const min = [Infinity, Infinity, Infinity], max = [-Infinity, -Infinity, -Infinity];
for (let i = 0; i < v.length; i++) { const e = i % 3; if (v[i] < min[e]) min[e] = v[i]; if (v[i] > max[e]) max[e] = v[i]; }
const alto = max[2] - min[2];
const s = altoMm ? Number(altoMm) / alto : Number(mmU);
const cx = (min[0] + max[0]) / 2, cy = (min[1] + max[1]) / 2;
const n = v.length / 9, buf = Buffer.alloc(84 + n * 50);
buf.write('Crewdeck - 3dbuildllm (MIT)', 0);
buf.writeUInt32LE(n, 80);
const a = new THREE.Vector3(), b = new THREE.Vector3(), c = new THREE.Vector3(), nn = new THREE.Vector3();
for (let t = 0; t < n; t++) {
  const o = t * 9, pt = (k: number, w: THREE.Vector3) => w.set((v[o + k] - cx) * s, (v[o + k + 1] - cy) * s, (v[o + k + 2] - min[2]) * s);
  pt(0, a); pt(3, b); pt(6, c);
  nn.subVectors(c, b).cross(a.clone().sub(b)).normalize();
  let off = 84 + t * 50;
  for (const w of [nn, a, b, c]) { buf.writeFloatLE(w.x, off); buf.writeFloatLE(w.y, off + 4); buf.writeFloatLE(w.z, off + 8); off += 12; }
}
writeFileSync(salida, buf);
const mm = (k: number) => ((max[k] - min[k]) * s).toFixed(1);
console.log(`STL: ${n} triángulos · ${mm(0)} × ${mm(1)} × ${mm(2)} mm (ancho × fondo × alto)`);
