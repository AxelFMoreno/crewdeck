import cadquery as cq
resultado = (cq.Workplane("XY").box(60, 30, 8).faces(">Z").workplane().rect(44, 14, forConstruction=True).vertices().hole(5)
             .edges("|Z").fillet(3))
