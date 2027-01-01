#!/usr/bin/env python3
"""Complemento «Modelado 3D» de Crewdeck: ejecuta un script de CadQuery o de build123d y exporta lo que deja en
`resultado` (o lo que pasa a `mostrar(...)` / `show_object(...)`) a STEP y STL; después `malla.py` saca GLB, 3MF,
imagen e informe. Corre dentro de un contenedor sin red.

Uso: cad.py <modelo.py> <carpeta de salida>
Código de Crewdeck (ene-2027).
"""
import runpy
import sys
import traceback
from pathlib import Path

sys.path.insert(0, '/opt/modelo3d')
import malla  # noqa: E402


def main():
    script, salida = Path(sys.argv[1]), Path(sys.argv[2])
    texto = script.read_text('utf-8', 'replace')
    lib = 'build123d' if 'build123d' in texto else 'cadquery'
    mostrados = []
    ns = {'mostrar': lambda x, *a, **k: mostrados.append(x), 'show_object': lambda x, *a, **k: mostrados.append(x), 'show': lambda *x, **k: mostrados.extend(x)}
    try:
        g = runpy.run_path(str(script), init_globals=ns, run_name='__main__')
    except SystemExit:
        g = {}
    except Exception:
        # Solo las líneas del script del agente y el error (sin el interior de la biblioteca ni de este envoltorio).
        tipo, valor, tb = sys.exc_info()
        mias = [f for f in traceback.extract_tb(tb) if Path(f.filename).resolve() == script.resolve()]
        donde = ''.join(f'  línea {f.lineno}: {(f.line or "").strip()}\n' for f in mias)
        print('Error en el script:\n' + donde + ''.join(traceback.format_exception_only(tipo, valor)).strip())
        print('\nRESULTADO: error en el script (no se generaron archivos)')
        return 1
    obj = g.get('resultado', g.get('result'))
    if obj is None and mostrados:
        obj = mostrados if len(mostrados) > 1 else mostrados[0]
    if obj is None:
        print('El script no dejó nada que exportar: pon la pieza en `resultado = ...` (o llama a mostrar(pieza)).')
        print('\nRESULTADO: sin pieza')
        return 1
    stl, step = salida / 'modelo.stl', salida / 'modelo.step'
    try:
        if lib == 'build123d':
            import build123d as bd
            def forma(x):
                if isinstance(x, (list, tuple)):
                    return bd.Compound([forma(y) for y in x])
                for a in ('part', 'sketch', 'line'):
                    if not hasattr(x, 'wrapped') and hasattr(x, a):
                        x = getattr(x, a)
                if not hasattr(x, 'wrapped'):
                    raise TypeError(f'no sé exportar un {type(x).__name__}')
                return x
            f = forma(obj)
            bd.export_step(f, str(step))
            bd.export_stl(f, str(stl), tolerance=0.01, angular_tolerance=0.1)
        else:
            import cadquery as cq
            def forma(x):
                if isinstance(x, (list, tuple)):
                    return cq.Compound.makeCompound([forma(y) for y in x])
                if isinstance(x, cq.Assembly):
                    return x.toCompound()
                if isinstance(x, cq.Workplane):
                    vals = [v for v in x.vals() if isinstance(v, cq.Shape)]
                    if not vals:
                        raise TypeError('el Workplane no tiene ninguna pieza')
                    return vals[0] if len(vals) == 1 else cq.Compound.makeCompound(vals)
                if isinstance(x, cq.Shape):
                    return x
                raise TypeError(f'no sé exportar un {type(x).__name__}')
            f = forma(obj)
            cq.exporters.export(f, str(step))
            cq.exporters.export(f, str(stl), tolerance=0.01, angularTolerance=0.1)
    except Exception as e:
        print(f'No se pudo exportar la pieza: {e}')
        print('\nRESULTADO: error al exportar')
        return 1
    print(f'{"build123d" if lib == "build123d" else "CadQuery"}: pieza exportada a STEP y STL')
    sys.argv = ['malla.py', str(stl)] + (['--sin-imagen'] if '--sin-imagen' in sys.argv[3:] else [])
    return malla.main()


if __name__ == '__main__':
    sys.exit(main())
