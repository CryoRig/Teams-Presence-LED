$fn = 160;

part = "base"; // "base", "lid", "assembly"
enable_tail = false;
board_radius = 20;
board_clearance = 0.25;
board_thickness = 0.8;
base_radius = 23;
base_flat_y = 22;
floor_thickness = 1.6;
board_bottom = 6.2;
board_top = board_bottom + board_thickness;
base_height = 11.4;
ledge_width = 0.7;
ledge_height = 1.2;
usb_width = 12;
usb_bottom = 1.8;
usb_top = 7.4;
usb_insertion_width = 10.6;
usb_insertion_end = 20.95;
lid_height = 23;
face_thickness = 1.2;
lid_inner_radius = 21.3;
lid_outer_radius = 25.65;
lid_flat_y = 23.6;
skirt_inner_radius = 23.3;
skirt_flat_clearance = 0.3;
skirt_bottom = 5;
lock_angles = [0, 180, 270];
lock_turn = 15;
lock_lug_half_angle = 4;
lock_clearance_angle = 0.8;
lock_pocket_radius = 24.45;
board_hold_angles = [55, 140, 225];
tail_width = 15;
tail_end = 45;
tie_position = 39;

module ring(outer_radius, inner_radius, height) {
    difference() {
        cylinder(r = outer_radius, h = height);
        translate([0, 0, -0.01]) cylinder(r = inner_radius, h = height + 0.02);
    }
}

module flat_cylinder(radius, height, flat_y) {
    intersection() {
        cylinder(r = radius, h = height);
        translate([-radius - 1, -radius - 1, -0.01])
            cube([2 * radius + 2, radius + flat_y + 1, height + 0.02]);
    }
}

module flat_ring(outer_radius, outer_flat_y, inner_radius, inner_flat_y, height) {
    difference() {
        flat_cylinder(outer_radius, height, outer_flat_y);
        translate([0, 0, -0.01])
            flat_cylinder(inner_radius, height + 0.02, inner_flat_y);
    }
}

module lock_lug() {
    rotate([0, 0, -lock_lug_half_angle])
        rotate_extrude(angle = 2 * lock_lug_half_angle)
            polygon([[base_radius - 0.2, 6.4],
                     [24.15, 7.75],
                     [24.15, 8.75],
                     [base_radius - 0.2, 8.75]]);
}

module lock_slot(start_angle, angle_span, bottom, height, outer_radius = lid_outer_radius + 0.2) {
    rotate([0, 0, start_angle])
        rotate_extrude(angle = angle_span)
            translate([skirt_inner_radius - 0.2, bottom])
                square([outer_radius - skirt_inner_radius + 0.2, height]);
}

module board_lip() {
    rotate_extrude()
        polygon([[19.1, board_top + 1.2],
                 [20, board_top + 1.2],
                 [20, base_height + 0.1],
                 [21.6, base_height + 0.1],
                 [21.6, base_height + 3.5],
                 [19.1, base_height + 1]]);
    for (angle = board_hold_angles)
        rotate([0, 0, angle - 4])
            rotate_extrude(angle = 8)
                translate([19.15, board_top + 0.2])
                    square([0.8, 1.15]);
}

module base() {
    difference() {
        union() {
            flat_cylinder(base_radius, floor_thickness, base_flat_y);
            if (enable_tail)
                translate([-tail_width / 2, 20, 0])
                    cube([tail_width, tail_end - 20, floor_thickness]);
            translate([0, 0, floor_thickness])
                flat_ring(base_radius, base_flat_y, board_radius + board_clearance,
                          board_radius + board_clearance + 1, base_height - floor_thickness);
            translate([0, 0, board_bottom - ledge_height])
                ring(board_radius + board_clearance + 0.01, board_radius - ledge_width, ledge_height);
            for (angle = lock_angles) rotate([0, 0, angle]) lock_lug();
        }
        translate([-usb_width / 2, 18, usb_bottom])
            cube([usb_width, 10, usb_top - usb_bottom]);
        translate([-usb_insertion_width / 2, 18, usb_top - 0.01])
            cube([usb_insertion_width, usb_insertion_end - 18, base_height - usb_top + 0.02]);
        for (position = [[-11, 13], [-13.5, 4.2]])
            translate([position[0], position[1], -0.01])
                cylinder(d = 3, h = floor_thickness + 0.02);
        if (enable_tail) {
            for (side = [-1, 1])
                translate([side * 5.5 - 1.1, tie_position, -0.01]) cube([2.2, 3.2, floor_thickness + 0.02]);
            translate([-6.6, tie_position, -0.01]) cube([13.2, 3.2, 0.8]);
        }
    }
}

module lid_assembled() {
    union() {
        difference() {
            union() {
                translate([0, 0, base_height])
                    flat_cylinder(lid_outer_radius, lid_height - base_height, lid_flat_y);
                translate([0, 0, skirt_bottom])
                    ring(lid_outer_radius, skirt_inner_radius, base_height - skirt_bottom + 0.01);
            }
            translate([0, 0, base_height - 0.01])
                cylinder(r = lid_inner_radius, h = lid_height - face_thickness - base_height + 0.01);
            lock_slot(55, 70, skirt_bottom - 0.01, base_height - skirt_bottom + 0.02);
            for (angle = lock_angles) {
                lock_slot(angle - lock_lug_half_angle - lock_clearance_angle,
                          lock_turn + 2 * (lock_lug_half_angle + lock_clearance_angle), 6.8, 2.25,
                          lock_pocket_radius);
                lock_slot(angle + lock_turn - lock_lug_half_angle - lock_clearance_angle,
                          2 * (lock_lug_half_angle + lock_clearance_angle), skirt_bottom - 0.01, 4.07,
                          lock_pocket_radius);
            }
        }
        board_lip();
    }
}

module lid_print() {
    translate([0, 0, lid_height]) rotate([180, 0, 0]) lid_assembled();
}

if (part == "base") base();
if (part == "lid") lid_print();
if (part == "assembly") {
    base();
    lid_assembled();
}
if (part == "lock_check") intersection() {
    base();
    lid_assembled();
}
if (part == "lock_lift_check") intersection() {
    base();
    translate([0, 0, 0.2]) lid_assembled();
}