## v0.3.25

- No user-facing changes were mentioned since previous release


## v0.3.24

- Commit picker drag when leaving the widget
- Narrow time stretch warning
- Fix Lottie parent bake and layer edges
- Test profile presets and parent ids
- Fix warning string type
- Fix dead profile preset, layer windows and Lottie parent ids
- Keep the range end editable in the timeline
- Bake Lottie layer parenting into transforms
- Fix parameter comment
- Fix mask scope, empty booleans, remote errors and order dupes
- Fix diff abbreviation on multibyte text
- Test node tree cycle rejection
- Fix pivot keys, cyclic trees and pinch units
- Fix MCP scrub call
- Fix MCP seek Player calls
- Fix wedged guards, unguarded trees and stale control edits
- Document exclusive layer end and hide failed recovery
- Exclude the range end from timeline ticks and paste
- Use half-open layer windows
- Fix session borrows in export paths
- Scale SVG stroke widths with the element transform
- Add dropdown menu item role
- Repair main composition on project open
- Clamp timeline delta without overflow
- Guard precomp cycles
- Fix clip key move and grouping undo
- Cap raster sheet decode size
- Fix paste index shifts and reorder duplicates
- Convert typography font sizes to Sp
- Fix test selection borrows
- Store MCP property angles in degrees
- Store imported SVG rotation in degrees
- Test node order preservation
- Preserve node order in multi-node edits
- Fix Surface content_color type
- Bake group transform when ungrouping
- Fix session double borrows in save paths
- Fix resolver font data coercion
- Bump glam, linesweeper, usvg and other deps
- Bump rlobkit to 0.8.40
- Exclude golden tests from parallel run
- Run golden tests serially
- Format workspace
- fix: wesl via crates.io 0.6
- fix: drop wesl pin, repose uses 0.6
- fix: pin deterministic wesl
- Convert menu anchor px to dp
- Add selected fields to dropdown menu items
- Update offscreen descriptors for current wgpu
- Check out repose sibling in GPU, pages, and release workflows
- Use path deps on Repose 0.39
- Use core-splashscreen 1.2.0
- Bump cargo-rapk pin to 0.26.3
- Pin kotlin-stdlib version for dex
- Coordinate kotlin-stdlib for splashscreen dep
- Bump rlobkit-app-events to 0.8.22
- Use splash theme on Android
- move rlobkit to 0.8, refresh lock
- give wasm builds a 16 MiB stack
- uncomment workspace repose deps
- move to repose 0.38
- repose 0.35 migration
- fix: pin alignment lines drawn at wrong position (world vs screen coords)


## v0.3.22

- Add selected fields to dropdown menu items
- Update offscreen descriptors for current wgpu
- Check out repose sibling in GPU, pages, and release workflows
- Use path deps on Repose 0.39
- Use core-splashscreen 1.2.0
- Bump cargo-rapk pin to 0.26.3
- Pin kotlin-stdlib version for dex
- Coordinate kotlin-stdlib for splashscreen dep
- Bump rlobkit-app-events to 0.8.22
- Use splash theme on Android
- move rlobkit to 0.8, refresh lock
- give wasm builds a 16 MiB stack
- uncomment workspace repose deps
- move to repose 0.38
- repose 0.35 migration
- fix: pin alignment lines drawn at wrong position (world vs screen coords)


## v0.3.21

- uncomment workspace repose deps
- move to repose 0.38
- repose 0.35 migration
- fix: pin alignment lines drawn at wrong position (world vs screen coords)


## v0.3.17

- add raster import (for easier gameart imports)
- repl. pointer down calls with on_click, fix a mvp bug


## v0.3.16

- welcome owns the shell, not the viewport
- add extra-bin targets


## v0.3.14

- Update lib.rs
- one more...
- bump rlobkit
- linear gradient paint supp.
- revert artboard clip
- repose bump
- misc.
- artboard clip
- renamite mcp: shared ops, control channel, remote mode
- renamite mcp: stable node handles
- renamite mcp v2: timeline, clips, machines
- pathfinder in behavior-common
- renamite mcp server
- warp solve cleanup
- pin warp modifier
- variable-width strokes
- track live touch pointers by id
- Update Cargo.lock
- Update Cargo.lock
- replace renamite-text with repose


## v0.3.13

- one more...
- bump rlobkit
- linear gradient paint supp.
- revert artboard clip
- repose bump
- misc.
- artboard clip
- renamite mcp: shared ops, control channel, remote mode
- renamite mcp: stable node handles
- renamite mcp v2: timeline, clips, machines
- pathfinder in behavior-common
- renamite mcp server
- warp solve cleanup
- pin warp modifier
- variable-width strokes
- track live touch pointers by id
- Update Cargo.lock
- Update Cargo.lock
- replace renamite-text with repose


## v0.3.12

- bump rlobkit
- linear gradient paint supp.
- revert artboard clip
- repose bump
- misc.
- artboard clip
- renamite mcp: shared ops, control channel, remote mode
- renamite mcp: stable node handles
- renamite mcp v2: timeline, clips, machines
- pathfinder in behavior-common
- renamite mcp server
- warp solve cleanup
- pin warp modifier
- variable-width strokes
- track live touch pointers by id
- Update Cargo.lock
- Update Cargo.lock
- replace renamite-text with repose


## v0.3.11

- repose bump
- misc.
- artboard clip
- renamite mcp: shared ops, control channel, remote mode
- renamite mcp: stable node handles
- renamite mcp v2: timeline, clips, machines
- pathfinder in behavior-common
- renamite mcp server
- warp solve cleanup
- pin warp modifier
- variable-width strokes
- track live touch pointers by id
- Update Cargo.lock
- Update Cargo.lock
- replace renamite-text with repose


## v0.3.8

- restore the distinct keyframe glyph, the outline font has no filled circle
- derive every timeline hit test from the painted layout
- Revert "align timeline labels with canvas rows and make the record chip a toggle"
- Revert "point at the touch add-key routes in the empty timeline hint"
- point at the touch add-key routes in the empty timeline hint
- align timeline labels with canvas rows and make the record chip a toggle
- density scale the timeline chrome
- size every canvas marker in dp and drop the double-tap finish
- use one fill-varying glyph for the keyframe states
- show keyframes regardless of layer folding, mark keyed properties
- draw the pen preview curve and give the pen a way to finish
- add a overflow button since long press cannot be done on layers (they lose the drag func.)
- pin the zoom anchor and stop rail drags reaching the canvas
- zoom and pan finger center move fix
- make Escape close the number editor and bound its focus polling
- let a two-finger gesture take the pointer from a touch drag
- revert the name field sizing, it was not a defect
- clip inspector values to their field and grow the fields a little
- make the layer rename field focusable on touch
- let the focused panel own touch gestures, and keep finger drags off the zoom
- pin the number field's width instead of sizing it to its text
- let a field share its owner's focus cell
- centre the icon buttons in their rows
- clip the timeline canvas to its key area
- reserve the top app bar's height in the shell body
- pan, zoom and context-menu the timeline
- stop the compact tool palette above the viewport controls
- give the inspector's number fields the shared text field
- keep the compact tool palette to the left edge
- gate remaining persistent hints behind the same flag
- gate on-screen hints behind a flag
- two-finger canvas gestures and touch long-press context menu
- scroll the tool rail and palette, and pin the palette to the stage
- insets the shell body by the scaffold bars


## v0.3.7

- add rlobkit init line (missed)
- hide status bar


# Changelog

## v0.3.6

- cargo update
- fmt
- web: fix
- cargo update
- use the better textfield properties already in repose, and dnd for collapsable containers
- fix dropdown issue
- partial timeline shortcuts
- fix(ci): namespace the crate-publish concurrency group
- to preserve tooltip pos after recomp.

