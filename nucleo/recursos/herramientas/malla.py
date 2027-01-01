#!/usr/bin/env python3
"""Complemento «Modelado 3D» de Crewdeck: de una malla STL saca el GLB (visor de la sala), el 3MF (para el
laminador), una imagen (dos vistas) y un informe de impresión para la Bambu Lab A1 mini (180 × 180 × 180 mm).

Uso: malla.py <modelo.stl> [--sin-imagen]   (escribe modelo.glb, modelo.3mf y modelo.png al lado)
Solo usa numpy y la biblioteca estándar. Código de Crewdeck (ene-2027).
"""
import json
import struct
import sys
import zipfile
import zlib
from pathlib import Path

import numpy as np

CAMA = (180.0, 180.0, 180.0)  # A1 mini, en mm
PLA = 1.24  # g/cm³


def leer_stl(ruta):
    d = Path(ruta).read_bytes()
    if len(d) >= 84:
        n = struct.unpack_from('<I', d, 80)[0]
        if 84 + 50 * n == len(d):
            t = np.frombuffer(d, dtype=np.dtype([('n', '<f4', 3), ('v', '<f4', (3, 3)), ('a', '<u2')]), count=n, offset=84)
            return t['v'].astype(np.float64)
    vs = [list(map(float, l.split()[1:4])) for l in d.decode('utf-8', 'replace').splitlines() if l.strip().startswith('vertex')]
    return np.array(vs, dtype=np.float64).reshape(-1, 3, 3)


def soldar(tris):
    """Vértices únicos (a 1 µm) y caras como índices."""
    p = tris.reshape(-1, 3)
    clave = np.round(p * 1000).astype(np.int64)
    u, inv = np.unique(clave, axis=0, return_inverse=True)
    vert = np.zeros((len(u), 3))
    np.add.at(vert, inv.ravel(), p)
    cuenta = np.bincount(inv.ravel(), minlength=len(u))[:, None]
    caras = inv.reshape(-1, 3)
    caras = caras[(caras[:, 0] != caras[:, 1]) & (caras[:, 1] != caras[:, 2]) & (caras[:, 0] != caras[:, 2])]
    return vert / cuenta, caras


def cerrada(caras):
    """Cada arista la comparten exactamente dos triángulos (malla estanca)."""
    if not len(caras):
        return False, 0
    a = np.concatenate([caras[:, [0, 1]], caras[:, [1, 2]], caras[:, [2, 0]]])
    a.sort(axis=1)
    _, n = np.unique(a, axis=0, return_counts=True)
    malas = int((n != 2).sum())
    return malas == 0, malas


def volumen(vert, caras):
    v0, v1, v2 = vert[caras[:, 0]], vert[caras[:, 1]], vert[caras[:, 2]]
    return float(np.einsum('ij,ij->i', v0, np.cross(v1, v2)).sum() / 6.0)


def glb(vert, caras, ruta):
    pos = vert.astype('<f4')
    idx = caras.astype('<u4')
    b = pos.tobytes() + idx.tobytes()
    b += b'\0' * (-len(b) % 4)
    j = {
        'asset': {'version': '2.0', 'generator': 'Crewdeck malla.py'},
        'scene': 0, 'scenes': [{'nodes': [0]}],
        # El STL va en mm con Z arriba; glTF usa metros con Y arriba.
        'nodes': [{'mesh': 0, 'rotation': [-0.7071068, 0, 0, 0.7071068], 'scale': [0.001, 0.001, 0.001]}],
        'meshes': [{'primitives': [{'attributes': {'POSITION': 0}, 'indices': 1, 'material': 0}]}],
        'materials': [{'pbrMetallicRoughness': {'baseColorFactor': [0.79, 0.45, 0.31, 1], 'metallicFactor': 0.0, 'roughnessFactor': 0.7}}],
        'buffers': [{'byteLength': len(b)}],
        'bufferViews': [{'buffer': 0, 'byteOffset': 0, 'byteLength': pos.nbytes, 'target': 34962},
                        {'buffer': 0, 'byteOffset': pos.nbytes, 'byteLength': idx.nbytes, 'target': 34963}],
        'accessors': [{'bufferView': 0, 'componentType': 5126, 'count': len(pos), 'type': 'VEC3',
                       'min': pos.min(axis=0).tolist(), 'max': pos.max(axis=0).tolist()},
                      {'bufferView': 1, 'componentType': 5125, 'count': idx.size, 'type': 'SCALAR'}],
    }
    js = json.dumps(j, separators=(',', ':')).encode()
    js += b' ' * (-len(js) % 4)
    total = 12 + 8 + len(js) + 8 + len(b)
    with open(ruta, 'wb') as f:
        f.write(struct.pack('<III', 0x46546C67, 2, total))
        f.write(struct.pack('<II', len(js), 0x4E4F534A) + js)
        f.write(struct.pack('<II', len(b), 0x004E4942) + b)


def tres_mf(vert, caras, ruta):
    vs = ''.join(f'<vertex x="{x:.4f}" y="{y:.4f}" z="{z:.4f}"/>' for x, y, z in vert)
    ts = ''.join(f'<triangle v1="{a}" v2="{b}" v3="{c}"/>' for a, b, c in caras)
    modelo = ('<?xml version="1.0" encoding="UTF-8"?>\n<model unit="millimeter" xml:lang="es" '
              'xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><metadata name="Application">Crewdeck</metadata>'
              f'<resources><object id="1" type="model"><mesh><vertices>{vs}</vertices><triangles>{ts}</triangles></mesh></object></resources>'
              '<build><item objectid="1"/></build></model>')
    with zipfile.ZipFile(ruta, 'w', zipfile.ZIP_DEFLATED) as z:
        z.writestr('[Content_Types].xml', '<?xml version="1.0" encoding="UTF-8"?>\n<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                   '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                   '<Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>')
        z.writestr('_rels/.rels', '<?xml version="1.0" encoding="UTF-8"?>\n<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                   '<Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>')
        z.writestr('3D/3dmodel.model', modelo)


def png(img, ruta):
    h, w, _ = img.shape
    filas = b''.join(b'\0' + img[y].tobytes() for y in range(h))
    def trozo(t, d):
        return struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d) & 0xFFFFFFFF)
    Path(ruta).write_bytes(b'\x89PNG\r\n\x1a\n' + trozo(b'IHDR', struct.pack('>IIBBBBB', w, h, 8, 2, 0, 0, 0))
                           + trozo(b'IDAT', zlib.compress(filas, 6)) + trozo(b'IEND', b''))


def vista(vert, caras, giro, lado=700, rng=None, sentido=0):
    """Dibujo ortográfico con puntos sobre cada triángulo (sin OpenGL): giro alrededor de Z y 30° desde arriba."""
    g, e = np.radians(giro), np.radians(-60)
    rz = np.array([[np.cos(g), -np.sin(g), 0], [np.sin(g), np.cos(g), 0], [0, 0, 1]])
    rx = np.array([[1, 0, 0], [0, np.cos(e), -np.sin(e)], [0, np.sin(e), np.cos(e)]])
    p = (vert - (vert.min(0) + vert.max(0)) / 2) @ rz.T @ rx.T
    ext = max(np.ptp(p[:, 0]), np.ptp(p[:, 1]), 1e-9)
    esc = lado * 0.86 / ext
    p2 = p * esc
    t = p2[caras]
    nrm = np.cross(t[:, 1] - t[:, 0], t[:, 2] - t[:, 0])
    largo = np.linalg.norm(nrm, axis=1)
    ok = largo > 1e-12
    t, nrm, largo = t[ok], nrm[ok], largo[ok]
    nrm = nrm / largo[:, None]
    if sentido:
        # Malla cerrada y bien orientada (sentido = signo del volumen): fuera las caras de atrás.
        de_frente = nrm[:, 2] * sentido > 0
        t, nrm, largo = t[de_frente], nrm[de_frente] * sentido, largo[de_frente]
    nrm[nrm[:, 2] < 0] *= -1  # de cara a la cámara (las mallas del agente pueden venir con caras al revés)
    luz = np.array([-0.35, 0.45, 0.82]); luz /= np.linalg.norm(luz)
    tono = 0.28 + 0.72 * np.clip(nrm @ luz, 0, 1)
    area = largo / 2
    n = np.clip(np.ceil(area * 6).astype(np.int64), 1, None)
    tope = 12_000_000
    if n.sum() > tope:
        n = np.maximum(1, (n * (tope / n.sum())).astype(np.int64))
    cual = np.repeat(np.arange(len(t)), n)
    r = rng.random((len(cual), 2))
    fuera = r.sum(1) > 1
    r[fuera] = 1 - r[fuera]
    a, b, c = t[cual, 0], t[cual, 1], t[cual, 2]
    pts = a + r[:, :1] * (b - a) + r[:, 1:] * (c - a)
    x = np.clip((pts[:, 0] + lado / 2).astype(np.int64), 0, lado - 1)
    y = np.clip((lado / 2 - pts[:, 1]).astype(np.int64), 0, lado - 1)
    pix = y * lado + x
    orden = np.lexsort((-pts[:, 2], pix))
    pix_o = pix[orden]
    prim = np.concatenate([[True], pix_o[1:] != pix_o[:-1]])
    sel = orden[prim]
    img = np.zeros((lado * lado, 3), dtype=np.float64)
    lleno = np.zeros(lado * lado, dtype=bool)
    base = np.array([201, 110, 76], dtype=np.float64)
    img[pix[sel]] = base * tono[cual[sel], None]
    lleno[pix[sel]] = True
    img, lleno = img.reshape(lado, lado, 3), lleno.reshape(lado, lado)
    # Huecos sueltos (píxeles sin ningún punto rodeados de pieza): la media de sus vecinos.
    for _ in range(2):
        suma = np.zeros_like(img); n = np.zeros((lado, lado))
        for dy, dx in ((-1, 0), (1, 0), (0, -1), (0, 1)):
            m = np.roll(lleno, (dy, dx), (0, 1)); suma += np.roll(img, (dy, dx), (0, 1)) * m[..., None]; n += m
        hueco = ~lleno & (n >= 3)
        img[hueco] = suma[hueco] / n[hueco][:, None]
        lleno = lleno | hueco
    img[~lleno] = (244, 242, 237)
    return np.clip(img, 0, 255).astype(np.uint8)


def main():
    args = sys.argv[1:]
    if not args or args[0].startswith('--'):
        print('uso: malla.py <modelo.stl> [--sin-imagen]', file=sys.stderr)
        return 2
    ruta = Path(args[0])
    tris = leer_stl(ruta)
    if not len(tris):
        print('La malla está vacía: el modelo no tiene volumen.')
        print('\nRESULTADO: malla vacía')
        return 3
    vert, caras = soldar(tris)
    est, malas = cerrada(caras)
    med = vert.max(0) - vert.min(0)
    vol = abs(volumen(vert, caras)) / 1000.0
    cabe = all(m <= c + 1e-6 for m, c in zip(sorted(med), sorted(CAMA)))
    tal_cual = all(m <= c + 1e-6 for m, c in zip(med, CAMA))
    base = ruta.with_suffix('')
    glb(vert, caras, base.with_suffix('.glb'))
    tres_mf(vert, caras, base.with_suffix('.3mf'))
    lineas = [
        f'Medidas: {med[0]:.1f} × {med[1]:.1f} × {med[2]:.1f} mm (X × Y × Z)',
        f'Triángulos: {len(caras)}',
        f'Malla cerrada: {"sí" if est else f"no ({malas} aristas abiertas o repetidas)"}',
    ]
    if est:
        lineas.append(f'Volumen: {vol:.1f} cm³ (unos {vol * PLA:.0f} g de PLA si fuera macizo)')
    lineas.append('A1 mini (180 × 180 × 180 mm): ' + ('cabe' if tal_cual else 'cabe si lo giras' if cabe else 'NO cabe: hay que escalarlo o partirlo'))
    if min(med) < 0.8:
        lineas.append(f'Ojo: mide {min(med):.2f} mm en su lado más fino (la boquilla de 0,4 mm no lo imprime bien).')
    if '--sin-imagen' not in args:
        rng = np.random.default_rng(1)
        sentido = int(np.sign(volumen(vert, caras))) if est else 0
        img = np.concatenate([vista(vert, caras, 35, rng=rng, sentido=sentido), vista(vert, caras, 215, rng=rng, sentido=sentido)], axis=1)
        png(img, base.with_suffix('.png'))
        lineas.append(f'Vistas: {base.name}.png (frente | atrás) · GLB y 3MF listos')
    print('\n'.join(lineas))
    res = 'bien' if est and cabe else 'la malla no es cerrada' if not est else 'no cabe en la A1 mini'
    print(f'\nRESULTADO: {res}')
    return 0 if est else 3


if __name__ == '__main__':
    sys.exit(main())
