# ngspice — overview

## What it is

ngspice is a **mixed-level / mixed-signal circuit simulator**: it parses a
SPICE-style netlist, assembles a circuit equation system, and solves it for a
set of analyses (operating point, transient, AC, noise, ...). It also
implements optional extensions: 2-D device simulation (CIDER), mixed-signal
code models (X-SPICE), and the OSDI Verilog-A interface.

The reference code in this repository is **ngspice 47+** (per
`configure.ac`: `ngspice_major_version = [47+]`).

## Lineage

Per `ngspice-ngspice/README`, ngspice is built from three open-source
packages plus community contributions:

| Origin | Role |
| --- | --- |
| **Spice3f5** | Berkeley SPICE3 circuit-level simulator core (netlist → circuit → matrix solve). Copyright Regents of the University of California (1985–1990 headers throughout). |
| **Cider1b1** | Couples the circuit simulator to a 2-D *device* simulator, so diodes/BJTs/MOSFETs can be modeled from cross-section and materials instead of compact-model parameters. |
| **Xspice** | Adds code modelling and a digital component simulation via an embedded event-driven algorithm (true mixed-signal). |

## Capability summary (reference)

- **Analyses** (catalog in `analyses.md`): operating point, transient,
  DC, AC, noise, transient noise, phase noise, distortion, transfer,
  pole-zero, sensitivity, signal path, operating-point transient,
  Monte Carlo, optimization, Fourier, plus RF/MW extensions
  (quasi-periodic AC / steady-state, harmonic balance, RF stability, load-pull).
- **Device models** (catalog in `devicemodels.md`): sources, controlled
  sources, linear passives, switches, BJTs (level 1/2/high-current/high-freq),
  diodes, JFETs, MESFETs, many MOS generations (up to BSIM4 v7 + SOI
  variants), VBIC, transformers, transmission lines.
- **Netlist/control language**: SPICE netlists, `.param`/`.func`
  expressions, control commands (`com_*.c`), measurement (``.measure``),
  probing, checkpoint/restore, `.include`.
- **I/O**: raw files (`rawfile.c`, `.raw`), plotting to X11/gnuplot
  (`plotting/`), SVG (`svg.c`), HPGL, hard copy (PostScript);
  `outitf.c` organizes the output file structure.
- **Interfaces / frontends**: interactive console (`main.c`),
  Tcl/Tk shell (`tclspice.c`), C shared library (`sharedspice.c`),
  MS Windows GUI (`winmain.c`, `frontend/wdisp/`),
  X-SPICE and OSDI hooks.

## Porting scope (for rgspice)

Settled. The scope decision (stages S1–S6 + post-MVP tail T1–T5, crate
split, permanently excluded features, solver and ground decisions) is
recorded in `../porting-plan.md` (single source of truth — no scope content
here).
