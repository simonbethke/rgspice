# ngspice — architecture

High-level view of how the reference is organized internally. Names below
are verified against the source; where a role is inferred from the name, it
is flagged with *(name)*.

## Layering

```
      src/          application entry points: console main, Tcl shell,
                    shared library, Windows front end, tools
frontend/           commands, netlist input, control-language parser,
                    vectors/results, output files, plotting
spicelib/           circuit model: analyses + device models + netlist→circuit parser
maths/              numerical core: ni (time-step engine), sparse/dense mats,
                    KLU, fft, poly, deriv
misc/               utilities: alloc, strings, hash, variable types, printnum
```

- `misc/` is the base layer (no SPICE knowledge).
- `maths/` depends on `misc/`.
- `spicelib/` depends on `maths/` + `misc/`; it is self-contained and
  contains the simulator core: build a circuit, run the analyses.
- `frontend/` depends on `spicelib/`; it owns *user-facing* parsing,
  commands, and I/O.
- `src/` wires everything together through the interface table (below).

## The interface table (`IFsimulator` / `SIMinfo`)

`src/ngspice.c` defines `SIMinfo`, the central dispatch structure: every
frontend call for nodes, instances, models, tasks, and analyses goes
through the `IFsimulator` function table to concrete `CKT*`
implementations in `spicelib/` (e.g. `CKTinit` → new circuit, `CKTnewNode`,
`CKTbindNode`, `CKTcrtElt` → new instance, `CKTmodCrt` → new model,
`CKTnewTask`/`CKTnewAnal` → analyses). The frontend never sees raw
circuit internals beyond this boundary and the shared `*defs.h` structs
(`cktdefs.h`, `devdefs.h`, `acdefs.h`, `trandefs.h`, ...).

This is the classic Spice3 split: **frontend / spicelib / numerical
interface** in one binary, with the optional shared-library entry
(`sharedspice.c`) reusing the same core.

## Core abstractions (Spice3 conventions)

Verified object names (from the dispatch table and `*defs.h`):

| Object | Meaning | Manager |
| --- | --- | --- |
| `CKTcircuit` | One simulated circuit: node list, instance list, models, tasks, LHS state | `cktic.c` (create), `cktload.c` (matrix build), `cktdojob.c` (run driver) |
| `CKTnode` | A net/equation at a terminal; node parameters incl. `nodeset`, `ic`, node type | frontend `input` via `CKTnewNode/CKTbindNode/CKTfndNode` |
| `Device` (instance) | One netlist device line; stamps itself into the circuit matrix | `devdefs.h`, per-device `dev*.c` |
| `Model` | Parameterized model shared by many instances (`model=` lines) | `CKTmodCrt`/`CKTmodParam`/`CKTmodAsk` |
| `Subckt` | Subcircuit definition; instance expansion is done in `frontend/subckt.c` | `subckt.c`, `typesdef.c` |
| `Task` (analysis job) | One analysis with its own parameter list and process/askq callbacks | `analysis.c` dispatch; `trandefs.h`, `acdefs.h`, `noise.defs`, ... |

## Per-run pipeline

Reconstructed from directory structure and file naming (see
`repository-layout.md` for the mapping):

1. **Read** — `frontend/inp.c` drives input (lines, `.include`, command
   processing via `inpcom.c`); `spicelib/parser/*` (passes 1–5, parse tree,
   symbol table, `inpeval` expression evaluation) turns netlist into
   circuit objects: `CKTinit`, nodes/instances/models via the
   `SIMinfo` table, subcircuit expansion from `frontend/subckt.c`.
2. **Setup** — `analysis.c` dispatches to the requested analysis:
   `{name}setp`.c sets validated parameters (e.g. `TRANsetParm` in
   `transetp.c`, `ACsetParm`, `DCsetParm`, `NOISEsetParm`, `TFsetParm`,
   `PZsetParm`, `SENSsetParm`, `SPsetParm` ...).
3. **Stamp** — `spicelib/analysis/cktload.c` assembles the LHS matrix for
   the current analysis kind, calling each instance's stamp routine;
   initial conditions via `cktic.c`, `cktsen*`, mask/name handling
   (`cktmask.c`, `cktnames.c`, `cktmapn.c`, `cktfnd*.c`).
4. **Solve** — `maths/ni/*` drives the Newton loop per
   time/frequency point (`niinit`, `niiter`, `niconv` convergence check,
   `nipred` prediction, `niaciter` for AC sweeps); `maths/sparse/*` factors
   and solves; `maths/KLU/` is the alternative sparse solver; `maths/dense/`
   for S-parameter ops on the dense matrix.
5. **Process** — the analysis's process file marches time/frequency
   (`traninit.c`/`tranaskq.c` transient, `dcop.c`/`dctrcurv.c` DC sweep,
   `acan.c`/`acaskq.c` AC, `noisean.c`/`nsetparm.c` noise, `tfanal.c`,
   `pzan.c`, `sensaskq.c`, `span.c`, `optran.c`, `dlt*.c` distortion,
   `sopt` Monte Carlo), calling the taskq/askq callbacks; results are
   accumulated into vectors.
6. **Results** — `frontend/vectors.c`, `points.c`, `rawfile.c`
   (`.raw`), `outitf.c` (file layout), `plotting/` + `svg.c` + `hpgl.c`
   for output; `measure.c`/`fourier.c` for post-processing.

## Per-device contract (Spice3 convention)

Each device in `spicelib/devices/<dev>/` provides a model (parameter
list, defaults, `devmodel`), an instance (`dev*`), and stamp/init/update
callbacks. Exact per-device parameter tables are defined in the C source
and mirrored by the generated help in `src/ngspice.txt` — the single
authoritative machine-readable reference for model parameters to consult
while porting any device.

## Porting notes (to be refined as work progresses)

- The `SIMinfo`/`IFsimulator` boundary is a natural *trait boundary* in
  Rust: a trait between the frontend and the spicelib port.
- The per-analysis `{setparm, process, askq}` triplet is also a clean
  trait-shape (`Analysis::set_param`, `Analysis::process`,
  `Analysis::askq`).
- Numeric core (`ni`, `sparse`, KLU, `fft`, `poly`, `deriv`) is
  independent of the frontend; a Rust port of these blocks can be tested
  against `maths` C output without touching the UI.
- `maths/deriv/` is only used by BJT/MOS models (per `INTERNALS`);
  `maths/KLU` is an *alternative* solver (an option), not the default.
