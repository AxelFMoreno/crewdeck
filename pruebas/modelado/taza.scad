difference() { cylinder(h=40, r=25, $fn=96); translate([0,0,3]) cylinder(h=40, r=22, $fn=96); }
translate([25,0,20]) rotate([90,0,0]) rotate_extrude($fn=48) translate([10,0]) circle(r=3, $fn=24);
