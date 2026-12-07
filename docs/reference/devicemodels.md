# ngspice — device models

`src/spicelib/devices/` has **one subdirectory per device model**. The
directories present in this checkout (56 total, verified on disk):

```
asrc  bjt  bsim1  bsim2  bsim3  bsim3soi_dd  bsim3soi_fd  bsim3soi_pd
bsim3v0  bsim3v1  bsim3v32  bsim4  bsim4v5  bsim4v6  bsim4v7  bsimsoi
cap  cccs  ccvs  cpl  csw  dio  hfet1  hfet2  hisim2  hisimhv1  hisimhv2
ind  isrc  jfet  jfet2  ltra  mes  mesa  mos1  mos2  mos3  mos6  mos9
nbjt  nbjt2  ndev  nport  numd  numd2  numos  res  soi3  sw  tra  txl
urc  vbic  vccs  vcvs  vdmos  vsrc
```

Grouped by function:

## Sources & controlled sources

| Dir | Model |
| --- | --- |
| `vsrc` | Voltage sources (sine, pulse, piecewise, etc.) |
| `isrc` | Current sources |
| `asrc` | Analog source *(name)* |
| `vcvs`, `vccs`, `ccvs`, `cccs` | Voltage-controlled voltage/current source, current-controlled source |
| `nport` | Nullport *(name)* |

## Linear passives

| Dir | Model |
| --- | --- |
| `res`, `cap`, `ind` | Resistor, capacitor, inductor |
| `urc` | Unit RC *(name, SPICE3 legacy "urc")* |
| `cpl` | Coupled (coupling) element *(name, verify semantics when porting)* |
| `tra` | Transformer (used in `tests/transmission`) |
| `txl` | Transmission line (used in `tests/transmission`) |
| `ltra` | Linear model *(name, verify when porting)* |

## Switches

| Dir | Model |
| --- | --- |
| `sw` | Basic switch (`LEVEL`) |
| `csw` | Controlled switch *(name, verify when porting)* |

## BJTs

| Dir | Model |
| --- | --- |
| `bjt` | Level-1 BJT (SPICE2 Gummel-Poon style) |
| `nbjt`, `nbjt2` | ngspice BJT variants *(name; `nbjt2` = improved model, verify when porting)* |
| `hfet1`, `hfet2` | High-frequency BJT (matches `tests/hfet`) |

## Diodes

| Dir | Model |
| --- | --- |
| `dio` | Generic diode |
| `vbic` | VBIC band-to-band tunneling BJT/diode (matches `tests/vbic`) |

## JFETs / MESFETs

| Dir | Model |
| --- | --- |
| `jfet`, `jfet2` | JFET (levels 1 and 2; `jfet2` = improved model) |
| `mes` | MESFET (see `tests/mes`) |
| `mesa` | MESA-type MESFET (see `tests/mesa`) |

## MOSFETs

| Dir | Model |
| --- | --- |
| `mos1`, `mos2`, `mos3` | SPICE2/3 level-1/2/3 MOS |
| `bsim1`, `bsim2` | Berkeley short-channel models gen. 1/2 |
| `bsim3`, `bsim3v0`, `bsim3v1`, `bsim3v32` | BSIM3 variants |
| `bsim3soi_dd`, `bsim3soi_fd`, `bsim3soi_pd` | BSIM3 SOI variants (double-depletion, front-depletion, partial-depletion) |
| `bsimsoi` | BSIM-SOI *(name, verify when porting)* |
| `bsim4`, `bsim4v5`, `bsim4v6`, `bsim4v7` | BSIM4 / BSIM4 v5/v6/v7 |
| `mos6` | Level-6 MOS (SPICE3f5, matches `tests/mos6`) |
| `mos9` | Level-9 MOS *(name; verify when porting)* |
| `vdmos` | VDMOS power MOSFET (see `README.vdmos`) |
| `soi3` | SOI level-3 MOS *(name; verify when porting)* |
| `numd`, `numd2`, `numos` | Numerical device models *(names; verify when porting)* |

## Other

| Dir | Model |
| --- | --- |
| `ndev` | Null/nonlinear device *(name; verify when porting)* |
| `hisim2`, `hisimhv1`, `hisimhv2` | HiSIM BJT family (high current, high voltage) (matches `tests/hisim*`) |

## Authoritative references

- **Per-device parameter tables and semantics**: the C source files in
  `spicelib/devices/<dev>/` and the generated help in
  `src/ngspice.txt` (search for the device name).
- **Expected behavior**: the regression suite
  `ngspice-ngspice/tests/<family>/` (e.g. `tests/mos6`, `tests/vbic`,
  `tests/bsim4`, `tests/transmission`) — these are the acceptance criteria
  for a Rust port of that family.
- **Feature docs**: `README-*.md` one-pagers in the repo root
  (`README.vdmos`, `README.rf`, ...) and `DEVICES`.
