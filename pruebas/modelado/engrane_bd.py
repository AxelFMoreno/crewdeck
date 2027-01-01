from build123d import *
with BuildPart() as p:
    Cylinder(20, 6)
    with PolarLocations(20, 12):
        Box(4, 5, 6)
    Hole(4)
resultado = p
