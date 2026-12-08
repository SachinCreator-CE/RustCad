# RustCAD

A tiny, fast 2D drafting + 3D solid CAD app in Rust, driven by one terse text
command language. The same language powers the desktop app, a headless CLI,
and an MCP server, so an AI agent can draw, model and edit with a few tokens
per change, name what it makes, and look at real previews with dimensions.

| | RustCAD | AutoCAD 2027 (for scale) |
|---|---|---|
| Install size | 5.2 MB app + 1.9 MB CLI (2D + 3D, font included) | ~4 GB, 25k files |
| 100k entities: build + save DXF | 0.22 s, 66 MB RAM | — |
| Load 9.5 MB DXF (100k entities) | 0.06 s | — |

## Build

```bash
cargo build --release
```

Binaries: `target/release/rustcad-gui` (desktop) and `target/release/rustcad` (CLI / MCP).

## Desktop app

```bash
target/release/rustcad-gui drawing.rcad
```

- Type commands at the bottom (`R 0,0 100,60`, `C 50,30 20`), or type a bare
  tool name (`L`, `C`, `M`, `TR`…) and click points. Toolbar buttons do the same.
- While a tool is active you can type a point (`@50,0`, `100<30`), a length
  (direct distance along the cursor), `c` to close a polyline, `u` to undo a segment.
- Snaps: endpoint, midpoint, center, quadrant, intersection, nearest (F3).
  Grid snap F9, ortho F8, grid display F7.
- Wheel zooms at the cursor, trackpad scroll pans, pinch zooms, middle-drag or
  Space+drag pans, `Z` zooms to extents.
- Click to select, drag left→right for window select, right→left for crossing.
  `#sel` in a typed command means the current selection (`RO #sel 0,0 45`).
- Enter/Space/right-click repeats or finishes; Esc cancels. ⌘Z / ⇧⌘Z undo/redo.
  Delete erases the selection; ↑/↓ recall earlier commands.
- Every action is logged as the command it ran, so the log is a reusable script.
- F4 (or the 3D button, or typing `3D four dims`) opens a live 3D preview:
  iso, four views or plan, with optional dimensions. It redraws on a background
  thread only when the drawing changes. Hovering shows an object's kind and name.
- The open file reloads automatically when another process (CLI, MCP, an
  editor) saves it. Entity ids are renumbered on reload, so the selection is
  cleared. Saves go through a temp file, and closing with unsaved edits asks first.

## CLI

```bash
rustcad -e 'R 0,0 120,80; C 15,15 6; CP #$ 90,0; T 5,-10 6 "PLATE"' -o plate.dxf -o plate.png
rustcad plan.dxf -e INFO                 # inspect a DXF
rustcad plan.rcad -e 'O #1 -20' -w       # edit in place (-w only writes .rcad, which is lossless)
echo 'L 0,0 100,0' | rustcad -o line.svg # piped
rustcad repl plan.rcad                   # interactive
rustcad help                             # full command reference
rustcad part.rcad -o part.png --view four --dims   # dimensioned 4-view sheet
rustcad part.rcad -o part.stl            # mesh for a slicer
```

## Examples

Small commented drawings in [`examples/`](examples), each a step-by-step
tutorial that names its parts. Run one with `rustcad examples/flange.rcad -o flange.png`
(or `-f` to see each statement's reply). Saving one back rewrites it without its comments.

- `bracket.rcad`: L-shaped plate with holes, a slot, centre marks and dimensions on layers.
- `flange.rcad`: 3D pipe flange with a hub, a bore and a polar array of bolt holes.
- `floorplan.rcad`: two-room plan with offset walls, door swings, furniture, labels and dimensions.
- `grille.rcad`: round speaker grille with a rectangular array of holes, extruded in one step.
- `shaft.rcad`: stepped shaft built from cylinder unions with a keyway, and the same part as one expression.
- `sheetmetal.rcad`: sheet-metal blank with an offset cut line, a fold line, relief holes and a 3D check.

## MCP server (Claude and other agents)

```bash
claude mcp add rustcad -- /absolute/path/to/target/release/rustcad mcp /absolute/path/to/drawing.rcad
```

Four tools with a tiny schema (the language reference travels once, in the
server instructions, and on demand through `inspect`):

| Tool | Does |
|---|---|
| `eval {cmds}` | run statements; each is one undo step; stops at the first error. Replies like `+3 ~1 -2` or `! error` |
| `tx {cmds, dry?}` | all-or-nothing: every statement applies as one undo step, or none does; `dry` checks without applying |
| `inspect {q?, view?, dims?, w?, h?}` | read-only queries (`LS`, `BB`, `AREA`, `HELP`…) and/or a rendered PNG: `plan`, `iso`, or `four` views (top, front, right, iso). `dims` adds overall dimensions, except on iso views and on a plan that has its own `DIM`s, which shows just those. Image sides are 64..2048 px; a larger request is scaled down, keeping the shape |
| `export {path, …}` | write `.rcad .dxf .svg .png .stl .obj` |

Every change autosaves to the drawing file, so an open `rustcad-gui` window
shows it live, and edits saved by the window are picked up before the next
call. Name objects (`BOX 0,0 100,60 20 =plate`) and address them as
`#plate`: names are saved in the file and survive reloads, ids may not.

Cost, measured (tokens ≈ bytes/4): the tool list plus instructions are about
1,200 tokens once per session (a little more for long drawing paths, which the
instructions name). Building a plate with four holes, a bored boss, a
rib and two dimensions, then exporting an STL, took 13 calls: about 260 tokens
of requests and 150 tokens of replies. An 800×600 four-view image is about
640 vision tokens, so images are opt-in. The server works in the drawing's folder, so relative paths in `export`,
`SAVE`, `EXPORT` and `IMPORT` land next to the drawing, and replies name the
absolute file written. Tool arguments of the wrong type, and keys a tool does not
take, are refused, never guessed. The server only serves `.rcad` files
(other formats would lose solids and names on autosave) and refuses `OPEN`
inside `eval`, which would replace the served drawing; use `IMPORT`.

## 3D

Solids are CSG trees stored as one readable expression, meshed on demand:

```
BOX 0,0 100,60 20 =plate          box from corner to corner, 20 tall
CYL 25,30 10 40 -10 =hole         cylinder: centre, radius, height, base z
SUB #plate #hole                  boolean: plate minus hole
CYL 75,30 12 35 =boss; UN #plate #boss
AD #plate                         overall dimensions
EXPORT bracket.stl
```

The file keeps the history as an expression you can read and edit:
`S box(0,0,0 100,60,20) - cyl(25,30,-10 10 40) + cyl(75,30,0 12 35) =plate`.
The plan view shows each solid's footprint; `inspect view=four` (or
`rustcad file.rcad -o out.png --dims`) renders top, front, right and
isometric views with a z-buffer, real text and dimensions.

## Command language

```
RustCAD 2D+3D CAD. Statements split by ; or newline. Case-insensitive. // comment
Points: x,y | @dx,dy (rel. last pt) | r<deg | @r<deg | @ (last). Numbers accept + - * / ( ) pi
Select s: #3 | #3-7 | #2,5,9 | #* | #$ last created | #@layer | #@"my layer" | #name | #bed* | #:S (kind: L C A PL T H DIM S)
Name: end any creating command with =name (several: name.1 name.2..) | N s name | N s - (clear)
Draw: L p p.. | PL p p.. [c] | C p r|p | A c r a0 a1 (deg, CCW) | A3 p p p | R p p | PG c r n [rot]
      T p h "text" [rot] | H p p p.. [/ p p p..] (fill; inner loops are holes) | DIM p p [off] [h] | AD s [off] (overall dims of the geometry). Dim h: last dim's, else size/36
3D:   BOX p p h [z0] | CYL c r h [z0] | SPH c r [z] | EXT s h [z0] [each|one] (closed 2D; nested = holes; each: a solid per shape; one: all loops even-odd) | S expr
      UN s.. (union into first) | SUB s tools.. | IX s.. (intersect) | MZ s dz | RX s deg [y,z] | RY s deg [x,z]
      expr: box(x,y,z x,y,z) cyl(x,y,z r h [n]) sph(x,y,z r [n]) ext(z0 h x,y x,y x,y [/ ..]) #id; + - & ( ) (max 10000 terms); t | mv(dx,dy,dz) rz(deg [x,y]) rx(..) ry(..) sc(f [x,y,z]) xf(12 nums: 3x4 matrix by rows): | binds one term, so (a - b) | mv(..)
Edit: M s v|p p | CP s v|p p [n] | RO s c deg | SC s c f | MI s p p [m] (m: move) | E s..
      O s d [side_p] (+d outward/left) | TR #id pick_p | X s.. (explode) | AR s nx ny dx dy | PA s c n [deg] | CL s.. layer
      F #a #b r [pa pb] | F #pl r [p] (fillet; open pl; pa pb: on the parts kept; p: one corner, else all; r 0: sharp)
      CH: as F on lines and polyline ends (CH #pl: any polyline), d [d2] for r (chamfer) | EX #id pick_p (extend that end)
Layer: LA [name [aci]] (create/set current, list) | LAON name | LAOFF name
Color: CO aci|0 (for new objects; 0 = by layer) | CO s aci|0 (recolour)
Query: LS [s..] (long cut; LS! s full) | BB [s..] (solids: z too) | INFO | D p p | AREA s.. (solids: volume, surface) | ID p | INT s..
Other: U [n] | REDO [n] | NEW | OPEN f (not MCP) | SAVE [f] | EXPORT f.dxf|.svg|.png|.stl|.obj | IMPORT f.rcad|.dxf (merge)
Reply: +ids created  ~ids changed  -ids erased  ! error  (..) note
```

Solid expressions: `|` applies a transform to the one term before it, so move a
whole part as `(a - b) | mv(..)`. `EXT` makes nested closed outlines into holes
(an island inside a hole is solid again); `each` gives one solid per outline.
`BB` reports the z range of solids. Cylinders and spheres take an optional facet
count, and turning them keeps their facets exact.

Each statement is one undo step. Scripts stop at the first error and roll that
statement back. The native `.rcad` file is the same language, so drawings are
diffable, greppable and readable by an agent.

## Files

- `.rcad`: native, plain text commands.
- `.dxf`: read ASCII DXF R12–2018 (LINE, CIRCLE, ARC, LWPOLYLINE/POLYLINE with
  bulges, TEXT/MTEXT/ATTRIB, ELLIPSE/SPLINE approximated, INSERT/DIMENSION blocks
  exploded, solid HATCH/SOLID/TRACE as fills, per-object and ByBlock colours,
  mirrored objects; pattern hatches keep only their outline; POINTs and 3D faces
  skipped). Writes R12, which every CAD program opens; fills go out as SOLIDs.
- `.dwg`: not read directly. Convert with the free LibreDWG tool, then open the DXF:
  `dwg2dxf -o plan.dxf plan.dwg`. A real 8,400-object AutoCAD 2004 plan imports
  in 0.3 s and matches AutoCAD's own preview.
- Saving follows symlinks, keeps file permissions, refuses read-only files, and
  goes through an exclusively created temp file.
- `.svg`, `.png`: export. PNG views: `plan`, `iso`, `four` (top, front, right, iso),
  optionally dimensioned (`--view four --dims` on the CLI).
- `.stl` (binary), `.obj`: export of solids as closed triangle meshes; OBJ keeps
  one object per solid, named after it.

## Layout

```
crates/rustcad-core   geometry + CSG kernels, document + undo, command language, DXF/SVG/PNG/STL/OBJ
crates/rustcad-cli    `rustcad` CLI, REPL, MCP server
crates/rustcad-gui    `rustcad-gui` desktop app (egui + glow)
```

`cargo test` runs the kernel tests and headless GUI tests that drive the real
window code with synthetic keys and clicks. GUI test hooks: `RUSTCAD_RUN="cmds"`, `RUSTCAD_CURSOR=x,y`, `RUSTCAD_SCREENSHOT=out.png`
(with `RUSTCAD_SHOT_DELAY=seconds`) and `RUSTCAD_3D="four,dims"` (open the 3D preview
at start) let a script drive the app and capture the window.

## Not yet

Fillets and chamfers on solids, block editing, pattern hatches and
linetypes, editable splines (DXF splines import as fine polylines), binary DXF,
native DWG, STEP export. Solids are polygonal (cylinders 48 sides, spheres 32
by default) and DXF export writes them as 3DFACE meshes that come back only as
2D geometry. The 3D preview is a fixed-camera render, not an orbit view.
Preview text uses a Latin/Greek/Cyrillic font: other characters (CJK, arrows)
show as boxes in PNGs, while SVG and DXF keep the real text.

## Licence

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
