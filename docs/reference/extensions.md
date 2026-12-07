# ngspice — extensions (CIDER, X-SPICE, OSDI)

Beyond the SPICE core, the reference bundles four optional layers.
Whether the Rust port includes any of them is an open scope decision
(see overview, "Porting scope").

## CIDER — 2-D device simulation (`src/ciderlib/`)

Couples circuit-level ngspice to a *device/process* simulator, so that
diodes, BJTs, JFETs and MOSFETs can be described by their cross-section and
materials instead of compact-model parameters (see `README` and
`README.cpl-gc`, `examples/cider`).

| Subdir | Role |
| --- | --- |
| `input/` | Deck (process/deck) reader |
| `oned/` | 1-D device solver |
| `twod/` | 2-D finite-element device solver (the core) |
| `support/` | Shared support (mesh, io, numerics) |
| `notes/` | Design/implementation notes |

Circuit models that consume CIDER results: `src/ciderinit`,
`frontend/ciderinp.c`, and the `cider*` headers in `include/ngspice/`
(`ciderinp.h`, `cidersupt.h`).

## X-SPICE — mixed-signal / code models (`src/xspice/`)

Adds a code-modelling language and a digital/event-driven simulation
layer so that analog and digital (RTL-style) components can be simulated
in the same run (see `paranoia_parallel/`, `examples/digital`).

| Subdir | Role |
| --- | --- |
| `cm/`, `cmpp/` | Code-model language compiler + preprocessor |
| `verilog/`, `vhdl/` | Verilog/VHDL digital front ends (event driven) |
| `evt/` | Event-driven scheduler / core |
| `mif/` | Model import format (interface between netlist and models) |
| `icm/` | Interconnect models |
| `tlines/` | Transmission-line elements |
| `idn/` | Identifier / symbol tables for the digital model |
| `enh/` | Enhancements (extension hooks) |
| `examples/` | X-SPICE examples |
| `xspice.c` | Entry / glue to the ngspice core |

## OSDI — Verilog-A compact model interface (`src/osdi/`)

Connects ngspice to models compiled by the **OSDI** tool (a Verilog-A →
C compiler ecosystem) so that third-party compact models written in
Verilog-A can be loaded (see `README_OSDI.md`, `examples/osdi`).
All files in `src/osdi/` are `osdi*.c`:

Files in `src/osdi/` (verified on disk): `osdi.h`, `osdiaccept.c`,
`osdiacld.c`, `osdicallbacks.c`, `osdidefs.h`, `osdiext.h`, `osdiinit.c`,
`osdilegacy.h`, `osdiload.c`, `osdinoise.c`, `osdiparam.c`, `osdipzld.c`,
`osdiregistry.c`, `osdisetup.c`, `osditrunc.c`.

Expected roles (confirm against the C source when OSDI is actually
ported — not in scope now):

| File | Role |
| --- | --- |
| `osdiaccept.c` | Accept / register a compiled OSDI model |
| `osdiload.c` | Load a model (dynamic entry) |
| `osdiparam.c` | Parameter binding |
| `osdipzld.c` | Pole-zero load |
| `osdinoise.c` | Noise stubs for OSDI models |
| `osditrunc.c` | Truncation / model-reduction hook |
| `osdiacld.c` | Model attach |
| `osdicallbacks.c` | Callback plumbing |
| `osdiregistry.c` | Model registry |
| `osdisetup.c` | Setup/init of the OSDI layer |
| `osdiinit.c` | Startup init hook |
| `osdi.h`, `osdidefs.h`, `osdiext.h`, `osdilegacy.h` | Interface, definitions, extended API, legacy compatibility |

## Shared library — ngspice as a C library

`src/sharedspice.c` exposes the whole ngspice core as a shared C library
for host applications (see `README.shared-xspice`). This is an integration
surface, not a model or analysis — a Rust port would naturally expose a
similar public API once the core works.

## What a Rust port could do with these

- **CIDER**: a Rust 2-D finite-element simulator is a substantial
  project in its own right — almost certainly out of scope for an initial
  port. A thin C-FFI wrapper into the C CIDER would be the alternative if
  needed.
- **X-SPICE**: code-model + event-driven + digital front ends — again a
  second project. Same FFI-wrapper escape hatch.
- **OSDI**: pure glue + a few C-ABI boundaries; the *simplest* of the three
  to expose if a real need arises.
- **Shared library / public API**: this is a *natural* outcome of porting
  the core, not an extra item — plan the public surface while porting, not
  after.
