# ngspice — analyses

`src/spicelib/analysis/` holds all analysis code. The layout follows the
SPICE3 conventions: per analysis a **setparm** file (parameter validation),
a **process/askq** file (the marching driver and result callbacks), plus
shared circuit-level helpers. Files verified on disk.

## Core (SPICE3 heritage)

| Analysis | setparm | process / askq | Notes |
| --- | --- | --- | --- |
| Operating point (`.op`) | `cktic.c` | `cktdojob.c` | initial point, also the start of every other analysis |
| Transient (`.tran`) | `transetp.c` (`TRANsetParm`) | `traninit.c`, `tranaskq.c` | time-marching, NI loop via `maths/ni/` |
| DC (`dc`) sweep (`.dc`) | `dcsetp.c`, `dcop.c` | `dctrcurv.c`, `dctaskq.c` | device sweep curves |
| AC (`.ac`) | `acsetp.c` | `acan.c`, `acaskq.c` | frequency sweep |
| Noise (`.noise`) | `noisesetp.c`, `nsetparm.c` | `noisean.c` | noise analysis with output |
| Transfer (`.tf`) | `tfsetp.c` | `tfanal.c`, `tfaskq.c` | gain/impedance between terminals |
| Pole-zero (`.pz`) | `pzsetp.c` | `pzan.c`, `pzaskq.c` | small-signal poles/zeros (see `tests/polezero`) |
| Sensitivity (`.sens`) | `senssetp.c` | `sensaskq.c` | parameter sensitivities (see `tests/sensitivity`) |
| Signal path (`.span`) | `spsetp.c` | `span.c`, `spaskq.c` | signal path decomposition (ngspice) |
| Fourier (``.fourier``) | — (in `frontend`) | `frontend/fourier.c`, `frontend/com_fft.c` | Fourier of transient result |
| Monte Carlo (`.sopt`) | `cktsopt.c` | (dispatched) | statistical run-to-run (see `examples/Monte_Carlo`) |
| Optimization (`.opt`) | — | `frontend/com_optimize.c`, `frontend/ftesopt.c` | parameter optimization (ngspice) |
| Operating-point transient (``.optran``) | `optran.c` | `com_optran.h`, `optran.c` | op-point transient (ngspice) |

## Transient-noise / phase-noise / distortion

| Analysis | Files | Notes |
| --- | --- | --- |
| Transient noise | `frontend/trannoise/` (random and noise generators) + transient core | noise riding on a transient run (see `examples/transient-noise`) |
| Phase noise | `cktpsnoise.c` (in `analysis/`) | carrier phase noise (see `examples/rf`) |
| Distortion (1T/2T/multi-tone) | `cktdlti.c`, `cktdltm.c`, `cktdltn.c`, `distoan.c`, `daskq.c` (in `analysis/`) | DLT-I/2T/3T style harmonic/balance (ngspice) |

## RF / microwave extensions (ngspice)

Implemented as command front-ends plus analysis hooks:

| Feature | Files | Notes |
| --- | --- | --- |
| Harmonic balance | `frontend/com_hb.c`, `frontend/com_hbosc.c` | `com_hb` + `com_hbosc` |
| Quasi-periodic AC | `frontend/com_qpac.c` | periodic/quasi-periodic AC |
| Quasi-periodic steady-state | `frontend/com_qpss.c` | periodic/quasi-periodic PSS |
| Quasi-periodic noise | `frontend/com_qpnoise.c` | PQ-noise |
| Quasi-periodic XF | `frontend/com_qpxf.c` | PQ-XF |
| Load-pull | `frontend/com_loadpull.c` | RF load-pull |
| RF stability | `frontend/com_rfstab.c` | stability analysis |
| S-parameters | `frontend/com_presnp.c`; `maths/dense/` (dense matrix ops) | see `repository-layout.md`; `examples/rf` |

## Results and I/O plumbing (analysis → output)

| Piece | File |
| --- | --- |
| `.raw` vector format | `frontend/rawfile.c` |
| Result organization | `frontend/outitf.c`, `frontend/inventory.c`, `frontend/interp.c` |
| Plotting / hard-copy | `frontend/svg.c`, `frontend/hpgl.c`, `frontend/plotting/plotit.c`, `frontend/asciiplot.c`; `frontend/com_plot.c`, `frontend/com_gnuplot.c`, `frontend/com_pyplot.c` |
| Measurement (``.measure``) | `frontend/measure.c` |
| Checkpoint / restore | `frontend/com_checkpoint.c`, `frontend/com_cdump.c` |
| Breakpoints | `frontend/breakp.c`, `breakp2.c` |

## Porting priority (for rgspice)

This is a decision for the port — no scope is fixed yet. The *most
referenceable* set (matches the C regression catalog
`ngspice-ngspice/tests/`) is:

`op`, `tran` (with `intg` option), `tf`, `pz`, `sens` — those have
dedicated regression dirs. `ac`/`noise`/`mc`/`opt` add the rest of the
`tests/` coverage. The RF/MW extensions are the last thing a port of this
size would reasonably tackle.
