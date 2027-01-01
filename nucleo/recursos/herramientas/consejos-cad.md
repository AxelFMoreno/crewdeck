Consejos para OpenSCAD, CadQuery y build123d (Modelado 3D de Crewdeck)

Todo va en milímetros. La impresora de la casa es una Bambu Lab A1 mini: cama de 180 × 180 × 180 mm, boquilla de 0,4 mm.

Cuál usar
- OpenSCAD (.scad): piezas sencillas con cubos, cilindros y restas; muy rápido de escribir. Exporta STL (y Crewdeck saca GLB y 3MF).
- CadQuery o build123d (.py): piezas mecánicas con redondeos, chaflanes, agujeros y medidas exactas; además salen en STEP (para abrir en FreeCAD u otro CAD). Elige uno por script: se reconoce por lo que importa.

OpenSCAD
- Usa $fn (48–96) en cilindros y esferas para que no salgan facetados.
- Resta con difference() y deja 0,01 mm de más en los cortes (translate([0,0,-0.01])) para no dejar caras pegadas.
- Los echo() y WARNING salen en el informe: úsalos para comprobar medidas.

CadQuery
- import cadquery as cq
- resultado = cq.Workplane("XY").box(60, 30, 8).faces(">Z").workplane().hole(5).edges("|Z").fillet(3)
- Redondea (fillet) al final: si falla, prueba un radio menor o selecciona menos aristas.

build123d
- from build123d import *
- with BuildPart() as p:
      Box(60, 30, 8)
      fillet(p.edges().filter_by(Axis.Z), 3)
      Hole(2.5)
  resultado = p
- También vale el estilo algebraico: resultado = Box(60, 30, 8) - Cylinder(2.5, 8)

Para imprimir
- Paredes de 1,2 mm o más (tres pasadas de boquilla); nada por debajo de 0,8 mm.
- Agujeros para tornillos: 0,2–0,3 mm más que el tornillo (M3 → 3,3 mm).
- Piezas que encajan: 0,2 mm de holgura por lado.
- Voladizos de más de 45° necesitan soportes: mejor gira la pieza o pon chaflanes en lugar de redondeos en la cara de abajo.
- Mira siempre la imagen y la revisión (malla cerrada y si cabe) antes de decir que está lista.
