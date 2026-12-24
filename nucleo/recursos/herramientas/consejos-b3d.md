# Consejos para modelar con B3D

- Primero las formas grandes con `create sdf` + `sdf_union smooth:k`; los detalles de otro color (ojos, pico) como mallas aparte.
- `rot:` en primitivas SDF gira alrededor del ORIGEN del mundo, no de la pieza: para inclinar, mejor `sd_capsule a:… b:…`.
- Grosor mínimo ≈ 1,2 × voxelSize (con resolution:auto ~0,03): radios < 0,04 se pierden (avisa «exceeds 85%»).
- `sdf_displace` da textura (paja, roca), pero más de 0,03 puede abrir agujeros: sube smoothIters (4) o baja strength.
- Termina siempre con `verify_manifold <pieza>` (imprimible) y `verify_grounded <pieza>` (apoya en y=0).
- Escala: 1 unidad = 40 mm en el STL por defecto; `--alto-mm N` fija la altura final.
- Transformaciones (`at:`, `rot:`, `scale:`) en **línea propia** después de la primitiva: en línea con `sphere`/`cylinder` da «unknown parameter 'at'».
- `create loft capStart:true capEnd:true { ring [...] }` (las banderas sueltas sin `:true` no valen). Bueno para hojas y piezas con aristas vivas.
- La cámara de las vistas mira fija al origen: si el objeto mide más de ~1,6 unidades se corta. Mételo todo en `group x { … }` + `scale:` en la línea tras `}` (el STL no cambia con `--alto-mm`). Los contratos van con `x.pieza`.
- Metalness ≥ 0,9 se ve negro (no hay entorno que reflejar): usa ~0,55–0,6.
