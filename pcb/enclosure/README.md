# TPL01B desk enclosure: prototype 7

Two-piece enclosure for the 40 mm TPL01B rev B PCB. The opaque lower part
holds the PCB; the translucent upper part is a removable diffuser. Both are
intended for PETG on the Snapmaker U1 with a 0.4 mm nozzle.

This revision has not yet been printed or mechanically or thermally qualified.
Check fit with the assembled board and the intended USB cable before use. Do
not force the PCB, connector, lugs, or lid. Prototype 7 encloses the bayonet
channels inside the diffuser wall while retaining the integrated PCB lip and
three contact points. It uses the unchanged prototype 5 bayonet base.

## Print

- In OpenSCAD, set `part = "base"` and `enable_tail = false`, then export as
  `TPL01B-base-v5.stl`. Set `part = "lid"` and export as
  `TPL01B-diffuser-v7.stl`; the lid is automatically oriented face-down.
- Print the base in opaque PETG with its broad flat underside on the bed. Print
  the diffuser in translucent PETG with its flat luminous face on the bed.
- Use a 0.2 mm layer height as a starting point and no supports. Use a brim
  if needed for adhesion, and remove it completely before assembly.
- Inspect the slicer preview carefully. The diffuser has internal overhangs at
  the enclosed bayonet channels. The PCB-retaining lip has a sloped connection
  to the diffuser. Verify these features and the
  channel openings are generated without support.
  Tune PETG bridging settings if necessary. The thin diffuser face should
  slice as solid layers, not sparse infill. Snapmaker Orca's command-line
  slicer crashed during the automated check; toolpaths are not verified.
- A textured bed gives the outward-facing diffuser surface a matte finish.
  Color, number of top layers, PETG translucency, and print settings affect
  the light pattern. Uniform illumination is not guaranteed.

The diffuser is up to 51.3 mm wide and the assembly is 23 mm tall. Each
bayonet channel has a nominal 1.2 mm outer wall. The USB-side relief remains
open to allow rotation; only the three bayonet channels are enclosed. The
default `enable_tail = false` base has no integrated cable-support tail or
cable-tie slots; provide independent strain relief so the cable does not load
the USB socket. Setting `enable_tail = true` adds a 15 mm wide tail extending
to 45 mm from center and two tie slots. This optional variant is not included
in the current prototype 5 base export and has not been fit-checked. The
diffuser has a 1.2 mm face and about 14.8 mm between its underside and the
nominal PCB top.
The nominal PCB top sits 4.4 mm below the rim when fully seated; the USB
opening is 12 mm wide by 5.6 mm high, with a 4 mm high bridge above it. A
hidden recess behind the bridge allows the connector to pass during PCB
installation. The flat outer face is approximately 3.05 mm beyond the modeled
socket mouth at the center, versus about 4.15 mm on prototype 3.

## Assembly

1. Disconnect power. With LEDs facing up, align the PCB's USB-C connector
  with the opening. Place the board on the inner ledge. It is not
  retained until the diffuser is locked, so keep the base level. Support the
  PCB by its edges, never by a component or the USB socket. If it does not
  fit without force, stop and adjust the model.
2. With the cable disconnected, hold the diffuser approximately 15 degrees
  clockwise from its final orientation, viewed from the LED side. Align the
  three vertical entry slots with the base lugs and lower the diffuser fully.
  Turn it counterclockwise to the stop; the flat USB sides then line up. The
  lip's three points limit upward PCB movement with a nominal 0.2 mm gap
  above the specified board thickness; they do not intentionally clamp it.
  To remove it, disconnect the cable, turn the diffuser clockwise and lift it.
  Do not force the lock. There is no separate anti-rotation detent, so check
  that the lid does not loosen in use. The PCB is loose once the diffuser is
  removed.
3. With the default no-tail base, provide independent cable strain relief. If
  using `enable_tail = true`, route a suitable tie through the tail slots and
  check that it grips the cable without loading the socket. In either case,
  the plug must seat fully without its housing pressing on the enclosure. The
  connector sits behind the outside surface; whether the plug housing must
  enter the opening depends on the plug's exposed metal length and shape. Test
  intended cables without forcing them.
4. The two holes on the underside reach the rear switches: RESET is closer to
  the USB opening, BOOT is farther from it. Their positions have been corrected
  for the board's orientation. Check alignment on the actual board before
  powering it. Use a thin nonconductive tool and do not press on other
  components.

## Adjustments and checks

The editable source is `TPL01B-case.scad`. In OpenSCAD, set `part` to `base`
or `lid` and export as STL. The optional cable tail is controlled by
`enable_tail` and defaults to off.
`assembly` shows the assembled parts; `lock_check` and `lock_lift_check`
show intersections when seated and lifted. The dimensional parameters include
board clearance, board thickness, hook radii, USB width, and diffuser thickness.
STL exports are not tracked; generate them locally from the source. Print a
test before changing multiple fit parameters at once.

The board file specifies 0.8 mm thickness, while the provided STEP board body
measures approximately 0.71 mm. The retainers are designed for the nominal
0.8 mm board; measure the real board if the fit is loose or tight. The STEP
uses a shorter inductor model than the specified 3 mm component, so the
digital check cannot establish clearance for that component by itself. The
nominal rear cavity is 4.6 mm deep, leaving 1.6 mm above a 3 mm part before
allowing for tolerances or solder.

Before extended operation, verify board retention, bayonet engagement and
removal, both switch holes, independent cable strain relief, and stability on a
desk. Check appearance across colors and brightnesses and assess temperature
after a sustained run. Radio performance in the enclosure has not been measured.