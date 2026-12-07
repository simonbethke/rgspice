# ngspice — repository layout

Top level of `ngspice-ngspice/` (all read-only):

| Path | Role |
| --- | --- |
| `configure.ac`, `autogen.sh`, `Makefile.am`, `m4/` | Autotools build system |
| `CMakeLists.txt`, `cmake/` | CMake build system (alternative) |
| `README` | Package overview and lineage (see `overview.md`) |
| `INTERNALS` | Code-organization notes (this document is based on it + source inspection) |
| `DEVICES`, `ANALYSES`, `FAQ`, `BUGS`, `ChangeLog`, `NEWS` | Reference material |
| `README-*.md` (cpl-gc, opran, rf, SEEgenerator, shared-xspice, tcl, vdmos, wavsim, UTF-8, OSDI...) | One-pagers for specific features |
| `examples/` | Feature/example netlists: `cider`, `control_structs`, `digital`, `inductive-systems`, `klu`, `loops`, `measure`, `memristor`, `Monte_Carlo`, `mos`, `noise`, `numparam`, `opran`, `osdi`, `p-to-n-examples`, `paranoia`, `plot`, `probe`, `proc2mod`, `rf`, `shared`, `SkywaterOpenSourcePDK`, `IHPOpenSourcePDK`, `snapshot`, `soa`, `soi`, `svg`, `tclspice`, `transient-noise`, `ddt`, ... |
| `tests/` | Regression suites per device family and analysis: `bsim1` `bsim2` `bsim3` `bsim3soi{dd,fd,pd}` `bsim4` `bsimsoi` `filters` `general` `hfet` `hisim{,hv1,hv2}` `jfet` `mes` `mesa` `mos6` `polezero` `regression` `resistance` `sensitivity` `transient` `transmission` `vbic` `xspice`, plus `bin/` (test drivers) |
| `man/` | Short manual pages |
| `paranoia_parallel/` | X-SPICE parallel ("Paranoia") examples |
| `visualc/` | MS Visual Studio project files |
| `Dockerfile`, `compile_*.sh`, `cross-compile*.sh` | Build scripts |

## `src/` — the C source

Top-level files in `src/` (application layer):

| File / dir | Role |
| --- | --- |
| `main.c` | `main()` entry (console ngspice) |
| `ngspice.c` | Config: the `SIMinfo` `IFsimulator` dispatch table binding the frontend interface to `CKT*`/analysis/numeric functions; device- and node-interface parameter tables (`nodeParms`, `SIMinfo`) |
| `tclspice.c` (`tclspice.map`, `spinit.in`, `tclspinit.in`, `pkgIndex.tcl.in`) | Tcl/Tk interactive shell |
| `sharedspice.c` | ngspice compiled as a shared library (C API for host applications) |
| `winmain.c/.h` | Windows application entry |
| `conf.c/.h` | Per-platform config |
| `devload`, `devaxis` | Module/device loading and device axis helpers |
| `ngmultidec.c` | Multi-device converter tool |
| `ngproc2mod.c` | Process→model converter tool |
| `ngsconvert.c` | Conversion helper |
| `ngnutmeg.c` | Outdated GUI (ngnutmeg) |
| `nghelp.c` | Outdated windowed help |
| `hist_info.c/.h` | History subsystem |
| `makeidx.c` | Index creation |
| `ngspice.txt` (~410 KB) | Generated help text (command and parameter reference) |

### `src/misc/`
Portability and general utilities: `alloc`, `string`, `dstring`,
`hash`, `ivars` (variable types), `engnotation`/`printnum` (numeric
formatting), `getopt_*`, `wlist`, `tilde`/`mktemp`, `util`, `misc_time`.

### `src/maths/`
Numeric core:

| Dir | Content |
| --- | --- |
| `ni/` | "New Integrator" iterative solver internals: `niaciter` (AC iteration), `niconv` (convergence), `niiter` (iteration), `nipred` (prediction), `ninpzmethod`, `nisenre` (series/redundant), `nireinit`, `nininit` — the Newton-loop engine behind circuit time steps |
| `sparse/` | Sparse LU factorization: `spbuild`, `spfactor`, `spsolve`, `spsmp`, `spalloc`, `spextra`, `spoutput`, `sputils` |
| `dense/` | Dense matrix ops used for S-parameters |
| `KLU/` | Alternative fast sparse solver (KLU) |
| `fft/` | FFT (internal or fftw interface) |
| `poly/` | Interpolation functions |
| `deriv/` | Partial derivatives used by BJT/MOS models |
| `cmaths/` | Functions for the control language |
| `misc/` | Various math support |

### `src/spicelib/` — "the Spice Library"
Per its `README`: *"It takes a circuit description and builds a simulator
from it."* Subdirs:

| Dir | Content |
| --- | --- |
| `devices/<dev>/` | One subdirectory per device model (see `devicemodels.md`); each has a model definition, parameter list, and equations |
| `analysis/` | Circuit-level (`ckt*`) plus per-analysis code (see `analyses.md`): `analysis.c/.h` (analysis dispatch), `cktload` (LHS assembly), `cktic` (initial conditions), `cktdojob` (run driver), each `{op,dc,ac,noise,tf,pz,sens,span,dlt*,optran,sopt}` triplet of `{setparm,process,taskq/askq}` files |
| `parser/` | Netlist→circuit construction: `inp2*.c` (line parsers), `inppas1..5.c` (parse passes), `inpptree.*` (parse tree), `inpsymt.c` (symbol table), `inpeval.c` (expression evaluation), `inpaname.c`/`inpapnam.c` (model/instance naming), `inpdoopt` (options), `inpkmods` (model lookup), `ifeval` |

### `src/frontend/` — I/O, commands, control language
Roughly 150 `.c` files:

| Group | Files |
| --- | --- |
| Command implementations (``.command``) | `com_ac.c` ... `com_*.c` (~40): `ac, ahelp, alias, asciiplot, cdump, chdir, checkpoint, compose, display, dl, dump, echo, fft, fileio, ghelp, gnuplot, hardcopy, hb, hbosc, help, history, let, loadpull, measure, optimize, option, plot, presnp, pyplot, qpac, qpnoise, qpss, qpxf, rehash, rfstab, set, setscale, shell, shift, state, strcmp, sysinfo, unset, wr_ic, xgraph` |
| Netlist input | `inp.c` (main input loop), `inpcom.c` (command processing), `inpcompat.c` (compatibilities), `inpc_probe.c`, `subckt.c` (subcircuit expansion), `define.c`, `quote.c`, `miscvars.c` |
| Control-language parser | `parse.c` + `parse-bison.y`/`parse-bison-y.h`, `evaluate.c`, `logicexp.c`, `typesdef.c` |
| Data plumbing | `vectors.c` (vector type), `points.c` (time/freq vectors), `dvec.c` (dynamic vectors), `rawfile.c` (`.raw` read/write), `outitf.c` (output file organization), `inventory.c`, `interp.c`, `streams.c` |
| Plotting | `svg.c`, `hpgl.c`, `plotit` (in `plotting/`), `asciiplot`; `plotting/` subdirectory: X11/gnuplot interfaces, curve and grid layout |
| Measurement / results | `measure.c` (``.measure``), `fourier.c` |
| Simulation support | `control.c` (control structures), `linear.c` (linear ops), `variable.c`, `dimens.c` |
| Misc | `breakp.c` (breakpoints), `signal_handler.c`, `terminal.c`, `resource.c`, `shyu.c` (history), `encodedet.c`, `get_phys_mem_size.c`, `sndprint.c`, `spec.c`, `where.c` |
| Subdirs | `plotting/` (X11, gnuplot, `plotit.c`), `trannoise/` (random + noise generators), `wdisp/` (MS Windows GUI), `parser/` ("C shell" front end), `numparam/` (parser for ``.param``/``.func``), `help/` (outdated windowed help) |

### `src/include/ngspice/`
134 header files for all of the above (`ngspice.h`, `ifsim.h`, `cktdefs.h`,
`devdefs.h`, `acdefs.h`, `trandefs.h`, `noise.defs`, `suffix.h`, `spice1.h`
conventions, etc.).

### `src/osdi/`
OSDI interface: `osdiaccept` (model acceptance), `osdilegacy`/`osdipzld`
(pole-zero load), `osdiparam`, `osdinoise`, `osditrunc`, `osdiext`,
`registry`/`setup`/`init`/`callbacks` — connects ngspice to OSDI-compiled
Verilog-A compact models (see `extensions.md`).

### `src/ciderlib/`
CIDER: `input/` (deck reader), `oned/` (1-D), `twod/` (2-D finite-element
device simulator), `support/` (shared), `notes/`. Device-level process
simulation (see `extensions.md`).

### `src/xspice/`
X-SPICE mixed-signal: `cm/` + `cmpp/` (code models), `verilog/`, `vhdl/`
(language front ends), `evt/` (event-driven core), `mif/` + `icm/`
(interconnect/models), `tlines/` (transmission lines), `idn/` (identifiers),
`enh/` (enhancements), `examples/`, `xspice.c` (entry).

## Not included in this checkout

- `src/tests` and `src/examples` do **not** exist under `src/` — tests and
  examples live at the top level (`ngspice-ngspice/tests/`,
  `ngspice-ngspice/examples/`).
