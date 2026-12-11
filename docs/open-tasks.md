# rgspice — open tasks from companion-project integration

Findings from feeding a real LTspice schematic (`webspice/jtk3.asc`, a tube
amp) through the companion netlist generator into rgspice, targeting `.op`
simulation. Source of truth for stage scope remains `porting-plan.md`; this
file collects verified gaps and proposed work items. Each item lists evidence
(file:line), proposed scope, and open questions. Per `AGENTS.md`: docs first,
failing test first for bugs, ask before deliberate divergences from the C
reference.

Status legend: `open` → `in progress` → `done`.

## R1 — Error ordering in `expand_x`: subcircuit lookup before parameter validation (bug)

**Status:** done (2026-12-04)

**Evidence:** `rgspice-core/src/parser.rs:1906` raises
`unknown subcircuit parameter '<p>'` while the `unknown subcircuit '<name>'`
check is at `parser.rs:1919`. An instance of an undefined subcircuit that
also passes parameters (e.g. `XOVERDRIVE 7 11 11 pot_log params: R=250k
Val=...`) therefore reports the misleading parameter error instead of the
root cause `unknown subcircuit 'pot_log'`.

**Scope:** Move the subcircuit-existence check ahead of parameter validation
in `expand_x`. Error message text unchanged.

**Tests:** Failing test first: X instance with undefined subname and one or
more parameters → expect `unknown subcircuit '<name>'`. Existing T1b tests
(`t1b_unknown_param_error`, ...) must keep passing.

## R2 — Subcircuit naming rules reject LTspice-real names

**Status:** done (2026-12-04) — option (a), C-faithful relaxation

**Evidence:** `is_subckt_name` / `is_subckt_param_name`
(`rgspice-core/src/parser.rs:606`/`613`) require a letter start followed by
`[A-Za-z0-9_]`. `6N2P-EV` → `invalid subcircuit name '6N2P-EV'`
(`parser.rs:557`). The LTspice MaxTubes.lib uses digit-start and hyphen names
extensively (`6N2P-EV`, `12L8GT_180V`, `TR008-12AX7LOV`, ...), and LTspice
accepts them.

**C reference finding (2026-12-04):** ngspice accepts digit-start and
hyphen names. `.subckt` names are read via `gettok`
(`ngspice-ngspice/src/misc/string.c:391`): a token ends at whitespace, comma,
or outside parentheses — there is no character-class validation.
`inp_fix_subckt` (`inpcom.c:3762`) likewise extracts the name as a
non-whitespace/non-quote substring. `6N2P-EV` is a valid ngspice subcircuit
name. rgspice's letter-start rule was stricter than C.

**Decision (2026-12-04, user):** relax to the C rules — any non-empty
whitespace-free token. Implemented: `is_subckt_name` and its error removed
(unreachable after the relaxation; C has no such error);
`is_subckt_param_name` relaxed to non-empty (only fires on an empty pname,
e.g. pair token `=5` — defensive guard, recorded as divergence in
`netlist-subset.md` "T1b — divergences from C"). Grammar, error table, and
test table updated in `netlist-subset.md`; error table in `spec.md`.

**Tests:** `t1b_bad_param_name` replaced by `t1b_digit_start_param_name`
(digit-start formal accepted, override binds by name); `t1b_maxtubes_style_names`
added (`6N2P-EV`, `12L8GT_180V` subckt names). 27 required cases.

## R3 — `{param}` brace syntax and behavioral `VALUE={expr}` sources

**Status:** done (2026-12-04)

Two layers:

1. **Brace substitution.** `value_with_params` (`rgspice-core/src/value.rs:100`)
   substitutes bare parameter names only (T1a simple form). LTspice syntax
   wraps references in braces (`{Gain}`, `{CCG}`), and the companion
   generator emits them unexpanded. Braces are LTspice-specific (not ngspice);
   supporting them is a deliberate divergence and requires asking first
   (`AGENTS.md` "Boundaries"). Alternative: expand braces upstream in the
   companion generator — then no rgspice change.
2. **Behavioral expressions.** MaxTubes.lib tube models are `.subckt` bodies
   of E/G sources with `VALUE={...}` expressions using arithmetic and
   functions (`PWR`, `PWRS`, `LOG`, `EXP`, `SQRT`, `ABS`, `ATAN`, nested
   `V(n1,n2)` references, parameter names). T1a implemented E/G as linear
   sources only; expression evaluation exists in no stage of
   `porting-plan.md`. Without this, the committed tube goal ("tubes modeled
   as user subcircuits", `porting-plan.md` "Goal") cannot run MaxTubes.lib
   models.

**Open question:** Scope decision — new tail stage (e.g. "T6 behavioral
sources: `VALUE=` expressions with the LTspice/MaxTubes function set") vs.
subset (`.op`-only linearization)? Expression function set and error
behavior need a `netlist-subset.md` contract first.

**Decision (2026-12-04, user):** Full R3 in rgspice (not upstream brace
expansion in the webspice generator). Contract: `netlist-subset.md`,
"R3 — `{param}` braces and `VALUE={expr}` expression sources"; mirrored in
`spec.md` (scope section, `.param` row, instance-parameter section,
device-current section). Scope: brace substitution `{param}` at value
positions + `VALUE={expr}` behavioral E/G sources with the MaxTubes
function set, **`.op`-only**; B-sources, `I(...)`, PWL/tables out of
scope. Recorded divergences: braces wrap a plain parameter name (C wraps
full expressions); `PWRS` is a smooth signed gate `sgn(x)·|x|^a` (C
compat-mode is NaN for `x < 0`); `IF`/`PWR`/`PWRS` are native, not
injected compat `.func`s.

**Implementation:** `{param}` substitution in `value.rs`
(`brace_param`/`value_with_params`, used by `ParamContext::value` at value
positions); expression language in `expression/` (tokenizer, C-verified
grammar, eval, analytic derivatives); `VALUE={expr}` E/G recognized in
`parser.rs` (`device_expression`), parameters folded per instance
(`fold_expression_params`, valueless formal → has-no-value error at the `X`
line); `.op` MNA in `nonlinear.rs` (`load_expressions`): E = branch-current
unknown + linearized branch row, G adds no unknown (RHS
`b[n+] −= i0`, `b[n−] += i0`), re-evaluated each NI iteration. Tests:
`t3_brace_*`, `t3_expr_*` (required cases 1–7 of
`netlist-subset.md` "R3 — required test cases").

## R4 — `.include` / `.lib` support

**Status:** done (2026-12-04) — option (a), new include stage

**Decision (2026-12-04, user):** new `.include`/`.inc`/`.lib` stage with
C-like path resolution. Contract: `netlist-subset.md`, "Includes
(`.include` / `.inc` / `.lib`)"; mirrored in `spec.md` (statement row,
error rows, `line` note). Implementation: text-level splice pre-pass
before `logical_lines` in `parse`; include errors precede all parse errors;
error lines refer to the combined post-splice deck.

Scope choices recorded in the contract: resolution order is the C subset
absolute → including-file dir → cwd (no base-dir API parameter — that would
be a public-API change; `simulate(&str)` stays string-only); tilde,
`NGSPICE_OSDI_DIR`, exec-path, and `oldpath` steps out of scope; `.lib` =
plain include without sections (matches the C lt/ps-compat rewrite,
`inpcom.c:1478-1490`); cycles are an error (C recurses without a visible
limit — recorded divergence); no BOM/encoding detection.

**Tests:** rows 1–5 of "Includes — required test cases"
(`t1b_include_splices_netlist`, `t1b_include_nested_relative_to_including_file`,
`t1b_include_missing_file_errors`, `t1b_include_quoted_path_and_lib_alias`,
`t1b_include_cycle_errors`).

**Evidence:** `docs/spec.md:206` lists `.include` as unsupported; no stage in
`porting-plan.md` covers file inclusion. The jtk3 netlist carries
`.inc MaxTubes.lib`, and tube models live in external libraries.

**C reference finding (2026-12-04):** `.include`/`.inc` filenames are resolved
by `resolve_input_path` (`ngspice-ngspice/src/osdi/osdiregistry.c:108`), used
from the `.include` handler (`inpcom.c:1589`/`1596`). Resolution order:
1. absolute path → used as-is (`is_absolute_pathname`, `osdiregistry.c:112`);
2. `~/...` → tilde expansion;
3. `NGSPICE_OSDI_DIR` environment directory;
4. the directory of the including file (`inputdir`);
5. `Spice_Exec_Path`;
6. current working directory (`./name`).

So absolute paths work in C, and relative paths resolve against the including
file's directory first. The `.include` handler also tracks `oldpath` (most
recent `.include` directory) as a fallback (`inpcom.c:1592-1596`).

**Open question:** Options: (a) add `.include`/`.lib` as a new stage with C-like
resolution (at minimum: absolute paths + relative-to-including-file; contract in
`netlist-subset.md` first), or (b) document as non-goal and have the companion
project inline the needed `.subckt` blocks into the netlist before calling
`simulate()`.

## R5 — X-instance parameters without declared formals (open question)

**Status:** done (2026-12-04) — option (b), LTspice-style injection

**Decision (2026-12-04, user):** LTspice-style injection. Unmatched `X`-line
pairs are injected into the instance's parameter scope (instance-local, beats
a global `.param`); a valueless unmatched token behaves like a valueless
formal (global fallback, `has no value` error on body reference). Deliberate
divergence from C (which discards unmatched params silently), recorded in
`netlist-subset.md` "T1b — divergences from C". The `unknown subcircuit
parameter` error is removed. Body visibility is bare-name substitution only;
`{param}` braces still require R3, so MaxTubes.lib end-to-end still needs R3.
Tests: row 16 replaced (`t1b_unmatched_param_inert`), rows 28–30 added
(`t1b_injected_param_in_body`, `t1b_injected_param_beats_global`,
`t1b_injected_valueless_no_value`). 30 required cases.

**Evidence:** MaxTubes.lib `.SUBCKT TRIODE 1 2 3` declares no formal
parameters, yet `.SUBCKT 6N2P-EV 1 2 3` instantiates it as
`X1 1 2 3 TRIODE MU=100.26 EX=1.394 KG1=1651.8 KP=17950.75 KVB=524.4 VCT=0.50
RGI=2000 CCG=2.3p CGP=1.4p CCP=0.9p` (MaxTubes.lib:63–67), and the TRIODE
body references `{MU}`, `{KP}`, ... directly. rgspice rejects this with
`unknown subcircuit parameter 'MU'` (`parser.rs:1906`, T1b semantics:
parameters must be declared formals).

**C reference finding (2026-12-04):** ngspice silently discards unmatched
instance parameters — no error, and they do NOT enter the subcircuit scope.
`inp_fix_inst_line` (`ngspice-ngspice/src/frontend/inpcom.c:4187-4231`)
matches only subcircuit formals against instance params by name
(`inpcom.c:4206-4211`); unmatched instance params are freed/discarded. The
numparam path (`inpcom.c:1139`/`1184`, `inp_fix_for_numparam`,
`inp_fix_inst_calls_for_numparam`) uses the same function. So for
`.SUBCKT TRIODE` (no formals) + `X1 ... TRIODE MU=100.26`, C drops `MU`;
a `{MU}` reference in the body would be an undefined-parameter error at
evaluation, not a injected value.

**LTspice note:** Not verifiable from the C corpus. MaxTubes.lib working in
LTspice suggests LTspice injects unmatched instance params into the subcircuit
scope (or uses another mechanism) — unconfirmed.

**rgspice position:** Currently errors `unknown subcircuit parameter 'MU'` —
stricter than C (C discards silently). This is an undocumented divergence.

**Open question / options:**
- (a) C-faithful: silently discard unmatched X params (removes the error, but
  MaxTubes.lib still fails on `{MU}` in the body unless R3 injects or the
  companion handles it).
- (b) LTspice-style injection: inject unmatched params into the subcircuit
  scope so the body can reference them. This is a deliberate divergence from C
  and requires asking first (`AGENTS.md` "Boundaries"). It is the only option
  that makes MaxTubes.lib work end-to-end (combined with R3's `{param}`
  evaluation).
- (c) Keep the strict error (status quo) — blocks MaxTubes.lib compatibility.

Whichever is chosen interacts with R3: `{MU}` in the body requires R3's
expression evaluation; with (a), MU is undefined in the body scope anyway.

## R6 — `.param` expression values (done)

**Status:** done (2026-12-05)

**Motivation:** webspice hierarchical block symbols. The companion extracts a
user block schematic (`pot_log.asc`, LTspice `Version 4`) into
`.subckt pot_log 1 2 3` whose body carries the schematic's `.param` directives
as formals with expression defaults:

```
.param Ra=R*((Valmin/100)**2.7179)
.param Rb=R*(1-((Valmin/100)**2.7179))
.param Valmin=Val+0.01
```

Instances pass `params: R=1Meg Val=50` (or `R=25k Val=50`); body components
use `{Ra}`/`{Rb}` (R3 done, R5 injection done). rgspice currently cannot
evaluate any of this.

**Evidence:**
- `rgspice-core/src/parser.rs:219` — `.param` values are parsed with
  `parse_value` only; `R*((Valmin/100)**2.7179)` is not a value → parse error.
- `parser.rs:649–655` — body `.param` lines become formals with the raw
  default string; `expand_x` formal resolution (`parser.rs:2219–2243`) uses
  `value_with_params(raw, self.params, line)` — global scope only (instance
  overrides invisible to defaults), no dependency resolution between formals.
- `expression.rs` already has the full expression parser (`parse`, line 554;
  `**` → `Pow`/`PTpower`, lines 589–605) and `fold_expression_params`
  (`parser.rs:1772`) folds param refs — but `.param` values never reach them.

**Proposed scope:**
1. Shared helper `param_value(raw, scope, line)`: try `value_with_params`
   first (plain values incl. unit suffixes stay backward compatible), on
   failure fall back to `expression::parse` + `fold_expression_params` + `expression::eval`
   with a voltage closure that always errors (no `V(...)` in `.param`
   context).
2. Top-level `.param` table: iterative dependency resolution until stable
   (params may be declared in any order and reference each other); cycle →
   `parametric cycle involving '<names>'`.
3. `expand_x` formals: resolve instance overrides first, then formal defaults
   iteratively against global params + overrides + already-resolved formals;
   unknown ref → existing `unknown parameter '<p>' in expression`.
4. Docs: new stage section „R6 — `.param` expressions" in
   `netlist-subset.md`, including the deliberate divergence that SPICE unit
   suffixes (`k`, `Meg`, `p`, …) are NOT supported inside expression values
   (the `expr` tokenizer has no suffix support); plain `.param` values keep
   full suffix support via `parse_value`. The `pot_log` formulas above use no
   suffixes inside expressions, so they are unaffected.

**Required test cases:**
- `.param x=y*2` with `y` defined → `x` usable in `{x}`/expressions.
- Reverse-order definition (`.param a=b` before `.param b=2`) → resolves.
- Formal default referencing an instance override:
  `.subckt s a b` / `.param x=a*2` / `.ends` + `X1 n1 n2 s params: a=5` →
  `x=10` (override beats nothing; default sees the override).
- Formal default referencing a global `.param`.
- Cycle (`a=b`, `b=a`) → `parametric cycle involving 'a', 'b'`.
- Unknown ref in expression → `unknown parameter '<p>' in expression`.
- Plain value with suffix (`.param p=1Meg`) unchanged (backward compat).
- Suffix inside expression (`.param p=1k*2`) → error (recorded divergence).

## R7 — `.model` lines: case-insensitive type/param names, paren-separated tokens

**Status:** done (2026-12-05)

**Motivation:** webspice `.op` of `Lumex.asc` fails with
`unknown model type 'D(IS=1N' (line 1474)` — an LTspice IDB `.model` line
(`MaxTubes.lib`, user model store, not in the repo) written in LTspice style:
upper-case type token, parameters packed in parentheses.

**Evidence:**
- `rgspice-core/src/parser.rs` `parse_model` matched the type token with
  case-sensitive `match typ_tok.as_str()` (`d`/`npn`/`pnp`/`sw`); the
  parameter loops matched bare names case-sensitively; `logical_lines`
  splits on ASCII whitespace only, so `D(IS=1N)` stayed one token.
- C reference: `INPdomodel` (`inpdomod.c:39-43`) tokenizes `.model` lines
  with `INPgetTok` (`inpgtok.c:28-90`), which treats `=`, `(`, `)`, `,` as
  token separators — the paren form is C-faithful (plain `gettok`,
  `string.c:391-422`, does not split on parens, but is not used for model
  lines). C type matching is case-sensitive `strcmp`
  (`inpdomod.c:46,76,87,118`); C parameter tables are lowercase
  (`strcmp(parm, "level")`, `inpgmod.c:151`).

**Decision (2026-12-05, user):** option (a) — extend the rgspice parser
(not upstream normalization in the webspice generator):
1. `.model` lines only: `(` and `)` act as token separators (split applied
   to the tokens after the model **name**, so `invalid model name`
   validation is preserved; empty fragments dropped; covers
   `+`-continuation-joined lines). Other lines keep whitespace-only
   splitting (their values may contain parens: `V(n)`, `VALUE={expr}`).
2. `.model` type token matched case-insensitively; sub-parsers and error
   messages receive/quote the token **as written** (`unknown model type
   'DIO'`), and `parse_model_bjt`'s pnp detection uses
   `eq_ignore_ascii_case`.
3. `.model` parameter names matched case-insensitively (rule-4 membership
   on the lowercased bare name; `model_rule45` quotes the original token in
   both branches, error text unchanged).
Deliberate divergence from C (case-insensitivity); recorded in
`netlist-subset.md` "S2 — divergences from C" and `spec.md`.

**Scope guards:** values are never lowercased (SI units case-sensitive:
`1M` = 1e6 vs `1m` = 1e-3); instance-line parameter matching stays
case-sensitive; model names stay case-sensitive; `global_bjt_models`
(subckt-expansion model-slot detection) matched `npn`/`pnp` case-
sensitively — made case-insensitive for consistency.

**Tests:** `s2_model_line_errors` updated (`.model X D` now parses);
new parse tests (upper-case type, paren form, space-separated upper-case
names, value case preserved `RS=1M` → 1e6, unknown type quoted as written,
`PNP` detection, `.param`/`VALUE=` paren regressions); required solver test
case 6 (`model_case_paren`, `netlist-subset.md` "S2 — required test
cases") = test 1 with `.model DM D(IS=1E-14 N=1)`.

## R8 - JFET support (`J` lines, `.model njf`/`pjf`) (done)

**Status:** done (2026-12-05) - level-1 scope

**Decision (2026-12-05, user):**
- (a) Level 1 only. Absent/`0`/`1` level → the JFET model; any other
  level → `jfet model level <n> not supported` (parse-time, one message).
  Level 2 (JFET2/PS) stays deferred.
- (b) Equations: the C-faithful **Sydney-University variant**
  (`jfetload.c:252-326`) — the classic textbook equations are
  `#ifdef notdef` in C and not ported.
- (c) Missing/wrong-type model on a `J` line → `unknown model '<tok>'`
  (the S2 device pattern) rather than C's default-model creation;
  divergence recorded in `netlist-subset.md` "R8 — divergences from C".
- (d) `temp=`/`dtemp=` supported: instance `temp` (parse-time fold with
  the model default) selects T = temp + 273.15 K; otherwise
  T = `.options temp` + `dtemp`. Model `tnom` parsed in °C + 273.15.
- (e) No rgspice change (companion-side webspice task, as recorded).

**Motivation:** the companion project feeds real LTspice schematics whose
`.op` simulation needs JFET devices. rgspice has no JFET support: a `J`
line fails with `unrecognized device '<name>'` and `.model X NJF(...)` with
`unknown model type 'NJF'`. S2 covers diode/BJT/switch only
(`netlist-subset.md` "Devices (S1)": "Rejected forms: … JFET …",
line 71).

**Evidence — current rgspice state:**
- `rgspice-core/src/parser.rs:1117-1128` — `DevicePrefix` table (`r c l v i d q
  s h e g f`), no `j`; unknown prefix → `unrecognized device '<name>'`
  (`parser.rs:1206-1208`).
- `parser.rs:1769` — `.model` type dispatch accepts only `d`/`npn`/`pnp`/`sw`.
- `rgspice-core/src/netlist.rs:329-336` — `ModelDef` enum: `Diode`/`Bjt`/
  `Switch` only.
- `parser.rs:2190-2232` (`device_bjt`) — `Q` lines require a declared BJT
  model; there is no BJT/JFET ambiguity to resolve (see C reference below).

**C reference (paths under `ngspice-ngspice/`, measured 2026-12-05):**
- **Prefix: JFETs use `J`, `Q` is BJT-only.** First-char dispatch:
  `inppas2.c:155-159` (`J` → `INP2J`), `198-202` (`Q` → `INP2Q`). The
  device type comes from the **model** (`GENmodType`, `cktcrte.c:38`), the
  prefix only selects the parser entry point. Cross-checks: a `Q` line with
  an NJF/PJF model fails `incorrect model type` (`inp2q.c:89-98`); a `J`
  line with a BJT model fails the same (`inp2j.c:50-58`).
- **`J` line grammar** (`inp2j.c`): `Jname D G S model [area] [OFF] [m=…]`
  — three nodes (drain/gate/source, **no substrate**; terminal names
  `jfet/jfet.c:84-88`), model required (`inp2j.c:38-49`); an unlabeled
  numeric value becomes `area` (`inp2j.c:77-80`). Missing model: C
  **creates a default model** instead of erroring (`inp2j.c:59-71`) —
  divergence question (c) below.
- **Level dispatch** (`INPfindLev`, `inpfindl.c:17-69`: substring search for
  `level`, default 1; `inpdomod.c:87-115`): level 0/1 → device `JFET`
  (`jfet/`), level 2 → device `JFET2` (`jfet2/`, the Parker/Statz "PS"
  model), any other level → `Only JFET device levels 1-2 are supported in
  this binary`. There is **no `jfetmod.c`/`jfetlev1.c`** in this tree (those
  are ngspice-18 names); level-1 equations are inline in `jfetload.c`.
- **Model parameters (level 1)** — table `jfet/jfet.c:49-81`, defaults
  `jfet/jfetset.c:30-115`: `vto`/`vt0` = −2, `beta` = 1e-4, `lambda` = 0,
  `rd` = `rs` = 0, `cgs` = `cgd` = 0, `pb` = 1, `is` = 1e-14, `n` = 1,
  `fc` = 0.5, `b` = 1.0, `tcv` = `vtotc` = `bex` = `betatce` = 0,
  `xti` = 3.0, `eg` = 1.11, `kf` = 0, `af` = 1 (noise params `nlev` = 2,
  `gdsnoi` = 1.0 irrelevant in `.op`). `NJF`/`PJF` are type flags that only
  set the polarity when true (`jfet/jfetmpar.c:69-78`; `NJF=1`, `PJF=−1`,
  `jfet/jfetdefs.h:265-270`). Temperature preprocessing `jfet/jfettemp.c:
  38-128`: `JFETbFac = (1−b)/(pb−vto)`, `tSatCur`, threshold shift via
  `vtotc` else `−tcv·ΔT`, `tBeta` via `betatce` else `beta·(T/Tnom)^bex`,
  gate-potential scaling, `fc` capped at 0.95 with warning.
- **Instance parameters** (`jfet/jfetpar.c:18-72`): `temp`, `dtemp`, `area`,
  `m`, `off`, `ic-vds`/`ic-vgs`, `ic=vds[,vgs]` vector; anything else
  `E_BADPARM`. Prime nodes (internal `rd`/`rs` drops) are created **only
  when `rd`/`rs` ≠ 0** (`jfet/jfetset.c:130-173`).
- **DC equations (level 1, `.op`)** — the **active** C equations are the
  Sydney University variant (`jfet/jfetload.c:252-326`): `betap =
  beta·(1+λ·vds)`, cutoff `vgst ≤ 0` → Id = 0, linear `vgst ≥ vds`,
  saturation below with doping-tail `Bfac` terms, inverse mode
  `290-326`. The classic textbook equations (saturation
  `Id = betap·vgst²`, linear `Id = beta·vds·(2·vgst − vds)`) are preserved
  **commented out under `#ifdef notdef`** (`jfetload.c:328-397`) — disabled
  in C. Gate diodes: `jfetload.c:227-248`, gate current is **nonzero in
  `.op`**.
- **Stamping (`.op` = MODEDC)**: Newton companion into direct matrix
  pointers, `jfetload.c:502-531` (RHS gate `+= m·(−ceqgs−ceqgd)` etc.; Y
  entries gdpr/gspr/gm/gds/ggs/ggd); `cd = cdrain − cgd` (`jfetload.c:402`).
  Charge/capacitor terms only under MODETRAN/MODEAC/etc.
  (`jfetload.c:403-475`) → `.op` sees pure resistive stamps. Non-convergence
  reporting via `CKTnoncon`/`CKTtroubleElt` (`jfetload.c:479-489`).
- **Level 2 (JFET2, deferred candidate)**: param table `jfet2/jfet2parm.h:
  15-54` (defaults include `p` = 2, `q` = 2, `xi` = 1000, `z` = 1, `vbi`/
  `pb` = 1, `vto` = −2, …); kernel `PSids` (`jfet2/psmodel.c:41-205`: dual
  power law, subthreshold softening `vst`, trap terms, channel-length
  modulation, self-heating); stamping same companion form
  (`jfet2/jfet2load.c:298-327`). Much larger kernel than level 1.

**Proposed scope (level 1, `.op` only):**
1. **Docs first**: contract section "JFET (`J` lines, `.model njf`/`pjf`)"
   in `netlist-subset.md` (grammar, parameter tables, equations, errors,
   required test cases) + `spec.md` sync (AGENTS.md protocol).
2. `.model` type tokens `njf`/`pjf` (case-insensitive per the R7 rule) →
   new `ModelDef::Jfet`; level dispatch: absent/0/1 → JFET model; `2` →
   `jfet model level 2 not supported` (JFET2 deferred, message pattern of
   the S2 BJT/VBIC rows); other → `jfet model level <n> not supported`.
3. `J` prefix in `DevicePrefix`; `Jn n_d n_g n_s <model> [params…]` — three
   nodes required (no substrate), model token required and must be a
   declared NJF/PJF model; wrong type or undeclared → the existing S2
   message pattern (`unknown model '<tok>'`) rather than C's `incorrect
   model type` (rgspice has no multi-type model namespace).
4. Instance parameters following the "Leading value and instance
   parameters (D/Q/S)" pattern: leading value → `area`; `area`, `m=`,
   `off`; unknown → rules 2/3 of that section with the JFET C table.
5. Model parameter table + defaults as above; capacitance/noise parameters
   (`cgs`, `cgd`, `kf`, `af`, `nlev`, `gdsnoi`) parsed but inert in `.op`
   (pattern of the diode `cjo`/`pj` rows).
6. Equations: **C-faithful Sydney-University variant**
   (`jfetload.c:252-326`) — see open question (b).
7. Stamping: Newton companion reusing the S2 solver infrastructure; prime
   nodes for `rd`/`rs` only when nonzero; gate diode currents included;
   `noncon`/trouble-element reporting as in S2.
8. **Out of scope**: level 2 (JFET2/PS), transient/AC/noise/distortion
   code paths, `ic=` initialization (no `.tran`/`.ic` in `.op`).

**Required test cases** (contract section lists the final set; draft):
- NJF in saturation and linear region — Id/gm/gds against hand-computed
  level-1 equations and a C ngspice reference run.
- PJF polarity (sign flip).
- Cutoff (`vgst ≤ 0`) → Id = 0, gate diode behavior.
- Gate diode current nonzero (`i(J…)` reported).
- `rd`/`rs` prime-node drop (and no prime nodes when 0).
- `m=` scaling; leading-value `area`.
- `off` instance flag.
- Temperature: `tcv`/`bex`/`betatce` model paths (`jfettemp.c`).
- Error rows: wrong model type on a `J` line; undeclared model; `J` line
  with a BJT model; level 2 message; unknown/unsupported parameter.
- Golden values from the read-only C corpus: `ngspice-ngspice/tests/jfet`
  fixtures where they exercise DC.

**Open questions (decisions needed before/at implementation):**
- (a) Scope: level 1 only (proposed) vs. level 1 + level 2 (JFET2/PS is a
  substantially larger kernel; deferred keeps this task small).
- (b) Equations: the C-faithful Sydney-University variant is the **active**
  C code; the simpler classic equations are `#ifdef notdef` (disabled).
  AGENTS.md "The C reference": C wins unless a divergence is recorded —
  proposing the classic equations requires asking first.
- (c) Missing model on a `J` line: C creates a default model
  (`inp2j.c:59-71`); rgspice could error `unknown model '<tok>'` like the
  S2 devices (proposed) — divergence to record.
- (d) `temp=`/`dtemp=` instance parameters: support in this task or defer
  with a `not supported` message (S2 BJT precedent to check).
- (e) **Companion interaction (not an rgspice change)**: the webspice
  generator currently synthesizes triode lines from `triode.asy`
  (`Prefix Q`) as `V1a 1 2 3 12AX7`. With C semantics `Q` is BJT-only and
  JFETs are `J` — the generator-side mapping (which prefix/model form the
  companion emits for tube/JFET symbols) is a webspice task; rgspice stays
  C-faithful (`J` = JFET, `Q` = BJT).

## R9 — `off` diode never converges in `.op` (FLOAT phase) (bug)

**Status:** done 2026-12-06 — C-faithful fix (decision (a): the proposed
FLOAT+off rhsOld path): `load_diode` forces `vd = 0` for `off` in the Fix
phase only; FLOAT+off falls through to the rhsOld + `dev_pnjlim` path like
a normal diode (`dioload.c:173-230` has no off special case). The noncon
guard `!(FIX && off)` is unchanged. Question (c) confirmed by test
`diode_off_op`: an off diode in `.op` conducts at the solved operating
point (identical results to the on-diode deck) — C semantics. Question
(b) (off audit for JFET/switch) done 2026-12-08 as a follow-up within
this task — resolution recorded under open question (b). Docs:
`netlist-subset.md` diode instance-parameter table + `.op` load init,
S2 test-table row 7; JFET off semantics + "R8 — divergences from C"
+ test-table row 11; switch model/instance state defaults.

**Motivation:** found during R8 verification (not introduced by R8). In
rgspice a diode with `off` in a `.op` circuit can never converge: FLOAT
must reach `noncon == 0` (`nonlinear.rs:1516-1523`), but the diode off path
forces `vd = 0` without calling `dev_pnjlim`, so `check` stays at its
initial 1 and the noncon guard fires in every FLOAT pass. C diverges:
there `off` only affects the Jct/Fix initialization; FLOAT+off computes
`vd` from `rhsOld` and runs `DEVpnjlim`, so a stable off diode keeps
`Check_dio = 0`. The bug is latent because no existing test puts an off
diode in a `.op` circuit (full suite green).

**Evidence — current rgspice state (`rgspice-core/src/nonlinear.rs`):**
- `load_diode` (:1827-1908): `check` starts at 1 (:1836). Jct+off →
  `vd = 0.0` (:1838-1844); the `_` branch (Fix and Float) also forces
  `vd = 0.0` for off (:1845-1848) and **never calls `dev_pnjlim`**, so
  `check` stays 1.
- noncon guard (:1875): `(phase != Phase::Fix || !d.off) && check == 1` —
  only Fix+off is excluded; FLOAT+off increments `noncon` unconditionally.
- Phase protocol (`niiter` :1490-1533): Jct → Fix is unconditional
  (:1525-1528), so Jct noncon is tolerated; Fix → Float requires
  convergence (:1529) and the guard excludes Fix+off; Float returns
  `Converged` only with `noncon == 0` (:1516, :1521) — unreachable for an
  off diode → iteration limit / gmin ladder exhaustion → nonconvergence
  error.

**C reference (`ngspice-ngspice/src/spicelib/devices/dio/dioload.c`,
measured 2026-12-05):**
- `off` appears only in the init phases: Jct+off → `vd = vdsw = 0`
  (:160-163); Fix+off → `vd = vdsw = 0` (:169-172).
- FLOAT (final `else` branch, :206-230) has **no off special case**: `vd`
  comes from `CKTrhsOld` (:208-209) and passes through `DEVpnjlim` with
  `&Check_dio` (:294-305). `Check_dio` starts at 0 (:58) and is only set
  to 1 by `DEVpnjlim` when the junction-voltage change is too large — a
  stable off diode keeps `Check_dio = 0`.
- noncon guard (:775-787) has the same shape as rgspice's
  (`(!MODEINITFIX || !DIOoff)` + `Check_dio == 1`) but never fires for a
  converged off diode because FLOAT+off takes the rhsOld/pnjlim path. Net
  C semantics: `off` zeroes the device only at Jct/Fix init; in FLOAT an
  off diode stamps like a normal diode (and can end up conducting at the
  solved operating point).

**Proposed scope (fix; decide (a) first):**
1. **Docs first**: make the diode section of `netlist-subset.md` explicit
   that `off` only affects Jct/Fix init (currently ambiguous).
2. C-faithful fix (proposed): in `load_diode`'s `_` branch, force
   `vd = 0.0` only when `phase == Phase::Fix`; FLOAT+off falls through to
   the rhsOld + `dev_pnjlim` path like a normal diode. The existing guard
   (:1875) then behaves correctly unchanged: FLOAT+off reports noncon
   only when `dev_pnjlim` actually flags it. Jct+off stays `vd = 0`.
3. Failing test first (AGENTS.md): off diode in a `.op` circuit → expect
   convergence (currently errors), with a golden check against a C ngspice
   run of the same small fixture.

**Required test cases:**
- Off diode in `.op` (e.g. source → resistor → `D … off` to ground):
  converges, no error; converged vd/current match a C ngspice reference
  run of the fixture.
- On-diode `.op` unchanged (existing diode tests keep passing).
- Genuinely nonconverging circuits still error (existing tests).

**Open questions:**
- (a) Fix approach: C-faithful FLOAT+off rhsOld path (proposed) vs.
  extending the guard to suppress noncon for off diodes in FLOAT as well
  (simpler, but diverges from C — asking first per AGENTS.md required).
- (b) Same audit for `off` on other devices — **resolved 2026-12-08**
  (follow-up within R9):
  - **JFET** fixed to the diode/BJT pattern (user decision, variant B
    "R9-konsistent"): off init (`vgs = vgd = 0`) in Jct/Fix only,
    FLOAT+off via rhsOld + `dev_pnjlim`/`dev_fetlim`, guard
    `!(FIX && off)`. Deliberate divergence from C recorded in
    `netlist-subset.md` "R8 — divergences from C": C's JFET noncon
    guard (`jfetload.c:479-480`) checks `(!MODEINITFIX)|(!MODEUIC)`
    with no `JFEToff` term (unlike diode/BJT), and the C off-init never
    calls `DEVpnjlim`, so `icheck` stays 1 → C counts noncon in
    Fix+off forever → C's `.op` with an off JFET never converges.
    Test `jfet_off` updated (failing test first): an off JFET conducts
    at the solved op point (`i(J1) = 1e-4`).
  - **Switch** audited clean: `switch.rs` is line-faithful to
    `swload.c` (Jct/Fix state machine, FLOAT hysteresis with the
    state1 = 0 artifact, noncon on FLOAT state change only); the
    default without `on`/`off` (off branch) matches C's calloc-
    zeroed `SWzero_stateGiven`. No code change; doc gaps closed
    (model-level `on`/`off` = `def_state` rgspice superset, first
    occurrence wins; instance fallback; default-state bullet).
  - **BJT** audited clean as a side check: `bjt.rs` off handling is
    C-faithful (off init in Jct/Fix only, guard `!(FIX && off)` like
    `bjtload.c:859`). No change.
- (c) Consequence to confirm with the user: under C semantics an `off`
  diode in `.op` may still conduct at the solved operating point (`off`
  only zeroes the init voltage). If the companion project expects
  "off = never conducts", that is a divergence decision, not a bug fix.

## R10 — Multi-error collection at parse level (collect instead of fail-fast)

**Status:** implemented 2026-12-05 — decisions (a)–(d) recorded below;
contract in `netlist-subset.md`, "R10 — Multi-error collection at the
parse level"; tests `t10_*` in `rgspice-core`.

**Motivation:** the companion feeds real LTspice schematics (`webspice/
Lumex.asc`, a tube amp) through its netlist generator into `.op`
simulation. rgspice is fail-fast: the first problem aborts the run, so the
user "slides" from one error to the next, re-running after each fix. The
request: keep parsing after an error and return a **list of all errors** at
the end.

**Evidence — current rgspice state:**
- `rgspice-core/src/parser.rs` raises `Err(Error::at(...))` at the first
  problem throughout (e.g. subcircuit formal validation :135, include
  handling :204, `.param` precedence :215); there is no collection path.
- Error *precedence* is documented behavior (`netlist-subset.md`: include
  errors precede all parse errors; T1b subcircuit errors precede every
  other error; T1a `.param` precedence). A multi-error mode changes or
  relaxes this contract → docs first.
- The include splice runs **before** `logical_lines` (`parse`): a missing
  include file currently aborts before any line is parsed, so later lines
  (and their line numbers) never exist — recovery semantics need a decision.

**Proposed scope (parse level only; solver stays single-error):**
1. **Docs first**: contract in `netlist-subset.md` — error-collection mode
   (which error classes are collected, ordering, recovery rules, line
   numbering after a failed include) + `spec.md` sync.
2. Collect parse-level errors instead of aborting: syntax errors, unknown
   models / subcircuits / parameters, invalid values, rule-2/3 instance
   parameter errors, `.param` errors. Errors reported in **line order**
   (deck order), deduplicated.
3. Recovery: on an error, skip the offending logical line (or instance)
   and continue with the next; downstream-cascading errors (e.g. a
   reference to a device whose line failed) are suppressed or capped
   (decision, open question (b)).
4. Solver aborts (non-convergence, singular matrix, no reference node)
   remain **single-error** — they are not parse errors.
5. Backward compatibility: the existing fail-fast API and error messages
   stay unchanged (all current tests keep passing); multi-error mode is
   opt-in (decision on API shape, open question (a)).

**Required test cases:**
- Netlist with several independent syntax errors → all collected, in line
  order; no cascade duplicates.
- Unknown model on a `J`/`Q`/`D` line + unknown subcircuit on an `X` line +
  invalid `.param` value → three collected errors.
- Missing include file → decided behavior (collect and skip the include
  line, or abort as today — open question (c)).
- Mixed error + valid lines: collected errors, and the netlist portion
  that parsed successfully is still usable/inspectable (decided in the
  contract).
- Single-error netlist: identical message to the fail-fast mode.
- Non-converging `.op`: still a single solver error, not collected.
- Fail-fast default: all existing tests unchanged.

**Open questions — decisions (2026-12-05, all recorded in the contract
`netlist-subset.md` "R10 — Multi-error collection at the parse level"):**
- (a) API shape: **new function** `simulate_collect(input) ->
  std::result::Result<SimulationResult, Vec<Error>>` (core + `rgspice-sim`
  re-export); the fail-fast `simulate` is unchanged.
- (b) Cascade policy: **collect everything, cap at 50** distinct errors
  (dedup by `(message, line)`); no cascade suppression. Errors sorted by
  deck line (fail-fast precedence relaxed in collect mode).
- (c) Missing include: **collect and continue** — the include line keeps a
  1:1 comment placeholder so line numbers stay deck-based.
- (d) Error shape: per error = `Error { message, line }` (existing type);
  `Err` carries only the error list — no partial circuit is exposed or
  solved. Solver errors stay single-error (one-element `Vec`).

## R11 — `K` mutual inductances: parser + MNA stamp + tests

**Status:** done (2026-12-05) — `k` range decision: **−1 ≤ k ≤ 1, error
outside** (user decision; deliberate divergence from C's warn-only, recorded
in `netlist-subset.md` "R11 — `K` mutual inductances"). No MNA stamp:
rgspice had no transient at the time, and C's `.op` mutual contribution is 0
anyway (`CKTag[0]` = 0 in DC) — results are identical with and without the
`K` line. The scope item "stamp the 2×2 relation" was deferred with
transient and is now implemented for `.tran` (R21, 2026-12-11).

**Evidence:** The companion (webspice) netlist generator sees LTspice `K`
lines (`K<n> <ind1> <ind2> <k>`, e.g. `K1 L1 L2 0.99`) for schematic
inductor-coupling symbols, but filters them out
(`web/src/sim/netlist.ts:146` `isKLine`) because rgspice raises
`unrecognized device 'K1'`. Circuits with coupled inductors therefore parse,
but simulate without the coupling. LTspice accepts `K` lines (the companion's
generator emits them verbatim from `.asc` schematics).

**Scope:**
- Parser: `classify` recognizes `K`; `dot_statement` parses `K<name> <node+> <node-> <node+> <node-> <k>` (two coupled inductor names + coupling coefficient), per `netlist-subset.md` conventions.
- MNA: stamp the coupled-inductor 2×2 relation `v1 = L1·di1/dt + M·di2/dt`, `v2 = M·di1/dt + L2·di2/dt` with `M = k·√(L1·L2)` (sign convention follows the `K` line node order); consistent with the existing `L`/`L`-through handling and the `.op` DC operating point (in DC the coupled inductors behave as shorts, coupling only matters for transient).
- Spec: document `K` support in `netlist-subset.md` (syntax, accepted `k` range — LTspice allows `0 < k < 1` (also `k = 0`?); divergence from the C reference to be asked before implementing, per `AGENTS.md`).

**Tests:** `.op` regression with two coupled inductors (shorts at DC, no
error); error paths: unknown inductor reference, `k` out of range, wrong
token count. Failing test first, per repo convention.

## R12 — `is_multiplier` panics on non-ASCII tokens (bug)

**Status:** done (2026-12-06) — both sites fixed with a char-boundary-safe
helper `starts_with_prefix_ignore_ascii_case` (compares over `chars()`);
ASCII behavior unchanged. Tests `multiplier_token` / `value_expression_token`
extended with non-ASCII cases (failing test first). Note: the "related
observation" below (trailing unit suffix) was already resolved separately
on 2026-12-05 (letters after a single-character SI suffix are ignored,
`netlist-subset.md` "Numeric values", solver test case 23).

**Evidence:** `is_multiplier` (`rgspice-core/src/parser.rs:1373`) checks
`tok.len() >= 2 && tok[..2].eq_ignore_ascii_case("m=")` — a byte-index slice
that panics when byte index 2 falls inside a multi-byte UTF-8 character.
`value.rs` accepts `µ` (U+00B5) as a micro suffix ("`U` and `µ` like `u`"),
so `1µ` (e. g. `C10 29 0 1µ`, LTspice-style micro value) is a valid value
token — but `is_multiplier("1µ")` panics: "end byte index 2 is not a char
boundary; it is inside 'µ'". Reproduced natively (2026-12-06) with the
webspice `Lumex.asc` netlist (include-expanded MaxTubes.lib + LTspice values
`1µ`/`22µ`). In the webspice WASM build the panic surfaces as
`RuntimeError: unreachable` (no panic hook, panic = trap).

Same pattern, latent: `parser.rs:2802` (`tok.len() >= 6 &&
tok[..6].eq_ignore_ascii_case("value=")`) — a token ≥ 6 bytes whose byte 6
falls inside a multi-byte character panics identically. Other `tok[..i]`
slices derive `i` from `find` on ASCII characters and are
boundary-safe.

**Scope:** char-boundary-safe prefix check (compare over `chars()`, or
`take(n)` on the char iterator); behavior for ASCII tokens unchanged. Both
sites (1373, 2802).

**Tests:** Failing test first: `is_multiplier("1µ")`, `is_multiplier("µ2")`,
`is_multiplier("m=µ")` → no panic, correct `true`/`false`; equivalent cases
for the `value=` check.

**Related observation:** LTspice tolerates a trailing unit suffix on values
(`V2 B1 34 320V`); rgspice answers `invalid value '320V'` (clean error, no
panic). Promoted to its own decision item R13 (2026-12-06).

## R13 — trailing unit suffix on values rejected (`320V`) (decision + feature)

**Status:** done 2026-12-06 — scope (b), letters only, implemented in
`value.rs`: the no-suffix branch of `parse_value` strips a trailing
ASCII-letter run and parses the prefix. Side effects recorded in
`netlist-subset.md` "Numeric values": `1e` = 1 (C-faithful, empty
exponent) and `1a` = 1 (LTspice-faithful; C reads `a` = 1e-18 —
decision 2026-12-08: status quo, see R14). `.param` error-class test
token `1abc` → `320V4`.

**Evidence:** LTspice accepts unit suffixes on values — the webspice
`Lumex.asc` (a working LTspice schematic) uses `SYMATTR Value 320V` on `V2`
(`V2 ... 320V` in the netlist). rgspice's value grammar (`value.rs`,
`netlist-subset.md` "Numeric values") knows only the SI suffix table and
rejects `320V` with `invalid value '320V'` (clean error, no panic). This is
the last blocker of the webspice Lumex repro: the browser `.op`-Analyse now
shows `simulation: invalid value '320V' (line 31)` (the `µ` trap, R12, is
fixed). Promoted from the R12 "related observation" (2026-12-05).

Current partial behavior: letters after a single-character SI suffix are
ignored (`10PF` = 10p, solver test `suffix_trailing_junk`). `V` is not an SI
suffix, so a bare `320V` still fails.

**C reference (checked 2026-12-06):** ngspice's value reader **accepts**
`320V` — the scale-character switch in `INPevaluate` ends with
`default: break` (`inpeval.c:191-193`), so an unrecognized letter after the
number is ignored and the plain value is returned. LTspice behaves the same
("Unrecognized letters immediately following a number or engineering
multiplier are ignored", LTspice IV help). Both references agree on
letter tails; the strict-C-vs-LTspice question is therefore moot for
letters.

**Decision (2026-12-06, user):** scope (b), restricted to letters — extend
the existing trailing-junk rule (currently: letters after a single-character
SI suffix are ignored, `10PF` = 10p, solver test `suffix_trailing_junk`) to
values **without** an SI suffix: `320V` = 320, `5V` = 5, `-320V` = −320,
`1kV` = 1000. Digit/operator/dot tails (`320V4`, `1k5m`, `5k.`) stay errors
— the existing documented restriction (`netlist-subset.md` "Numeric
values") applies unchanged; only the "no suffix at all" case joins it.
Scope (a) (known-units whitelist) and (c) (webspice strips suffixes)
rejected.

**Tests:** failing test first: `320V`, `5V`, `-320V`, `1kV` parse to the
numeric value; digit tails (`320V4`, `1k5m`) still error; existing
`suffix_trailing_junk` case unchanged.

## R14 — lowercase `g`/`t` value suffixes rejected (`1g`) (bug, C fidelity)

**Status:** done 2026-12-06 — `'g'`/`'t'` added to `suffix_factor`
(C-faithful `inpeval.c:144-151`); `netlist-subset.md` table now `g G`/
`t T`; implemented together with R13 (user decision 2026-12-06).

**Evidence:** The webspice `Lumex.asc` inlines `MaxTubes.lib`, which uses
`1g` for 1 GΩ resistors (`re1 7 0 1g`, `rcp 1 3 1g`, lib lines 572/574) —
the browser `.op` run reports `invalid value '1g'` (2×). rgspice's
`suffix_factor` (`rgspice-core/src/value.rs:21-22`) accepts only uppercase
`'G'`/`'T'`; the `netlist-subset.md` "Numeric values" table correspondingly
lists `G`/`T` uppercase only — unlike the paired `f F`, `p P`, `n N`,
`u U µ`, `k K` entries. This looks like an oversight, not a recorded
deliberate divergence. The C reference accepts both cases:
`ngspice-ngspice/src/spicelib/parser/inpeval.c:148-151` (`case 'g': case
'G': expo1 = expo1 + 9`) and `:144-147` (`t`/`T` = 1e12). LTspice's
multiplier table is explicitly case-insensitive ("The suffixes are not case
sensitive", LTspice IV help). Distinct from R13: no decision needed — C and
LTspice agree, so this is a pure C-fidelity fix. (The rgspice-specific
`M` = mega vs. `m` = milli rule is documented and deliberate; not touched
here.)

**Scope:** add `'g'` and `'t'` to `suffix_factor` (`value.rs`); update the
`netlist-subset.md` "Numeric values" table to `g G` and `t T`. Failing test
first, per repo convention.

**Related observation (not part of R14):** C also has `a`/`A` = 1e-18
(`inpeval.c:172-175`), missing from rgspice's table. Unlike `g`/`t` this is
**not** a pure fidelity fix: LTspice's table has no `a`, so LTspice ignores
it (`1a` = 1) while C reads 1e-18 — adding `a` to rgspice would be a
C-vs-LTspice divergence decision, not a bug fix.

**Decision (2026-12-08, user):** status quo — `a`/`A` stay out of the
suffix table; `1a` = 1 (LTspice-faithful, via the R13 letter-tail rule).
No code change; `netlist-subset.md` "Numeric values" updated from "open
decision" to the recorded decision.

**Tests:** failing test first: `1g` = 1e9, `1G` = 1e9, `5t` = 5e12, `5T` =
5e12; existing suffix tests unchanged.

## R15 — `Rser=` parameter on `L` lines (LTspice-specific, decision + feature)

**Status:** done 2026-12-06 — implemented (stamp variant; see decision
update below and the R15 section in `docs/netlist-subset.md`).

**Evidence:** The webspice `Lumex.asc` sets `SYMATTR SpiceLine Rser=10` on
six inductors L1–L6 (schematic lines 769–801); the netlist generator emits
them as `Rser=10` parameter tokens, and rgspice rejects every `=`-form
parameter on R/C/L lines (`rgspice-core/src/parser.rs:1564-1569`:
`unsupported parameter 'Rser' (not yet implemented in stage S1)`) — 6 errors
in the browser `.op` run. `Rser` (series resistance / ESR) is LTspice-specific:
the ngspice inductor supports only `ic`, `temp`, `dtemp`
(`ngspice-ngspice/src/spicelib/devices/ind/ind.c:14-18`) — there is no C
reference, so this is a compatibility feature, not a bug fix. DC relevance:
in `.op` an inductor is a short, so `Rser` remains as series resistance in
the winding branch and shifts the operating point (the Lumex L1–L6 are
transformer windings in B+ paths).

**Scope options:**
(a) accept `Rser=<R>` on `L` lines and model L + series R (internal split
    node; closest to LTspice semantics, affects `.op` results);
(b) accept and ignore `Rser` (parse-only — silently wrong DC wherever an
    inductor sits in a resistive path, not recommended);
(c) keep rejecting (status quo; the Lumex netlist keeps erroring).

**Decision (2026-12-06, user):** scope (a) — accept `Rser=<R>` on `L` lines
and model the inductor as L + series R (internal split node; the `Rser`
resistance remains in the winding branch, so `.op` results reflect it).
Scope (b) (accept & ignore — silently wrong DC) and (c) (keep rejecting)
rejected.

**Decision update (2026-12-06, user):** the implementation uses the
**stamp variant** instead of the literal split-node mechanism: a single `L`
element with an optional `rser` field; the `.op` branch row becomes
`v(a) − v(b) = Rser·i` via the extra stamp `A[j][j] -= Rser`. The `.op`
results are mathematically identical to the split-node modeling, without a
generated node name (no `v()` waveform leak, no subckt-renaming work).
Grammar, error messages and test cases: R15 section in
`docs/netlist-subset.md`.

**Open questions:**
- (resolved) (a) vs. (b) vs. (c) → (a), see decision above.
- Scope beyond `Rser` (other LTspice `L` attributes, e.g. initial current)
  is a follow-up, not part of this item.

**Tests:** failing test first: `L1 1 2 10 Rser=5` parses; `.op` with `Rser`
in a DC path matches the hand-computed drop (option (a) semantics);
existing `unsupported parameter` errors for other `=`-tokens (e.g. on `C`/
`R` lines) unchanged.

## R16 — `K` line with multiple inductors (LTspice variable-length syntax)

**Status:** done 2026-12-06 — `K<name> <ind1> <ind2> [<ind3> …] <k>` with
variable-length name list (last token `k`), `Mutual.inds: Vec<String>`
stored as-is (no pairwise expansion — K is validation-only in `.op`; the
pairwise expansion happens at `.tran` run build, R21), duplicates within
one line rejected after the `k` range check. Contract in
`netlist-subset.md` "R16", tests `t16_*`.

**Evidence:** The webspice `Lumex.asc` couples three inductors per winding
pair via `!`-directive TEXTs (schematic lines 808/809): `K1 L1 L2 L5 1` and
`K2 L3 L4 L6 1`, emitted verbatim by the generator. LTspice's K syntax is
`Kxxx L1 L2 [L3 …] <k>` — listing several inductors creates **all pairwise**
couplings (LTspice help "Circuit Elements Reference — K — Mutual
Inductance": `K1 L1 L2 L3 L4 1.0` = 6 couplings). rgspice R11
(`device_mutual`, `rgspice-core/src/parser.rs:1515-1528`) requires exactly
3 tokens (two inductor names + coefficient) and rejects the 4-token lines —
2 errors in the browser `.op` run.

**`.op` note:** `K` is parse/validate-only in `.op` (R11 recorded: no MNA
stamp; in DC the inductors are shorts and C's mutual contribution is 0 —
`CKTag[0]` = 0), so extending the syntax is cheap and cannot change `.op`
results; the pairwise stamping landed later with R21 (2026-12-11).

**Scope:** parser: `K<name> <L1> <L2> [<L3> …] <k>` — two or more inductor
names followed by the coupling coefficient in value position (last token);
validate every name against existing `L` devices (forward references valid,
as in `resolve_mutual`). Contract update in `netlist-subset.md` "R11 — `K`
mutual inductances"; the −1 ≤ k ≤ 1 rule and the missing-k rejection stay
unchanged.

**Open questions:**
- (resolved by default 2026-12-06) Duplicate inductor names within one `K`
  line (e.g. `K1 L1 L1 1`): **reject with a clear error** — lowest-risk
  default for a validate-only `.op` path; revisit if LTspice/C behavior
  demands otherwise.

**Tests:** failing test first: `K1 L1 L2 L3 0.99` parses with all three
names known; an unknown name in the list errors naming that inductor; the
2-name form is unchanged; `k` out of range still errors; too few tokens
(`K1 L1 0.99`) still errors.

## R17 — Subcircuit pin currents in `.op` results (`i(<chain>:<port>)`)

**Status:** done (2026-12-08) — implemented as planned below; contract
in `netlist-subset.md` § "R17" + `spec.md`, tests `t17_*` (5). The
shared-pin-net question (the KCL-complement formula attributed the full
external net current to each of ≥ 2 instances on a shared net) was
decided the same day: **switch to the exact internal-device-sum
formula** (`i` = Σ over the instance's own internal devices at the pin
net, true in all cases, identical values wherever each net has at most
one instance); docs and code updated. Also fixed en passant: `J` lines
inside subckt bodies were never renamed by the expander
(`rename_device` lacked the `'j'` case).

**Decisions (2026-12-08, user):** naming `i(<chain>:<port>)` where
`<chain>` is the instance refdes as written (`.` between nested refdes)
and `<port>` is the **1-based port number** (position in the `.SUBCKT`
node list, LTspice-style `Ix(U1:1)` — not the formal port name). Sign
convention: current flowing **into** the subcircuit through the pin; the
pin currents of one instance sum to 0 (KCL) for `gshunt = 0`. ngspice has
no native feature (grep-verified) → LTspice-compatible extension, rgspice
defines the semantics. Contract written in `netlist-subset.md` § "R17"
and `spec.md` § "Output"/"Sign conventions" **before** code (docs-first).
Implementation plan: `Circuit.instances` (refdes + pin→external-net map,
recorded in `expand_x`), `NonlinearSolution` terminal-current fields (re-stamp
for `D`/`Q`/`J` with `rs≠0`), pin-current waveforms appended in `op.rs`.
Hierarchical (unexpanded) subckts are out of scope — only flattened `X`
instances report pin currents.

**Motivation:** webspice renders the LTspice-style operating-point
report in its simulation dialog (one line per waveform,
`V(<node>): <value> voltage` / `I(<name>): <value>
device_current`). The LTspice reference report (`Lumex.asc` error
log) additionally lists **subcircuit pin currents** as
`Ix(<subckt>:<pin>) ... subckt_current` lines (e.g.
`Ix(U1:1) ... subckt_current`); rgspice's `.op` result carries only
`v(<node>)` and `i(<device>)` waveforms (`rgspice-core/src/op.rs`),
so the webspice report cannot reproduce those lines.

**Proposed scope:** report per-subcircuit terminal currents in the
`.op` result: for every expanded `X` instance, the current into each
subcircuit pin (sign convention to be decided against the C
reference / LTspice), exposed as additional waveforms
(`i(<subckt>:<pin>)` or a dedicated field) in `SimulationResult`.
Contract (`netlist-subset.md`, `spec.md`) first; open questions:
name/ordering scheme and whether unexpanded (hierarchical) subckts
are in scope.

**Tests (draft):** `.op` with one subcircuit instance → result
carries one current per subcircuit pin, summing to ~0 (KCL);
existing waveform output unchanged.

## R18 — `.op` solver performance on tube circuits (dense LU + iteration count)

**Status:** done (2026-12-08: real-Lumex re-measure confirms the dense
solver meets the target; see "Real-netlist re-measure" below. Dense
solver and C-faithful convergence unchanged; KLU stays a future option
gated on `.tran`.)

**Decisions (2026-12-07, user-approved scope "Profilen + Flachmatrix"):**

- No new serialization mode: the companion (webspice) writes the Lumex
  netlist to a file; rgspice consumes it via the bench harness env var
  `RGSPICE_BENCH_NETLIST` (see "Bench harness" below). The real Lumex
  fixture is not in the repo (companion side).
- Dense solver stays; C-faithful convergence defaults (`itl1`/`itl2`/
  `srcsteps`/ladders) stay. Results must be numerically identical.
- Jacobian cache (profiling-driven, flag for review): `differentiate`
  is structural and iteration-independent, so the derivative ASTs for
  the nodes an expression references are precomputed once in
  `NonlinearCircuit::new` (`ExpressionState::jacs`) instead of per Newton
  iteration. Bit-identity argument: unreferenced nodes yield a ±0.0
  Jacobian entry; matrix entries start at +0.0 and only ever receive
  `+=`/`-=` of finite values, and `x ± 0.0`/`x + (-0.0)` are no-ops, so
  skipping those stamps and `jsum` terms is a bit no-op. The cached
  list is kept in `node_names` order so `jsum` accumulates identically.
- Flat matrix (milestone 2): row-major `Dense` (`Vec<f64>`, field `n`)
  in `lu.rs` replaces `Vec<Vec<f64>>` in `solve`/`factor`/`refactor`/
  `solve_factorized`/`eliminate_step`, `mna::System.a`, and the `nonlinear` matrix
  fields; arithmetic order stays identical (bit-identity).

**Findings (2026-12-07, synthetic 48-tube MaxTubes-style circuit,
`n = 336`, 4 linear solves, release build):** baseline profiling showed
`load_expressions` dominated: 92 % expression eval/differentiation, 8 % LU
factor, ~0 % device stamps. After the Jacobian cache: wall min 182.5 ms
→ 17.5 ms; the flat-matrix step kept 17.4 ms (LU is compute-bound at
this size) with one allocation instead of n row vectors and no pivot-row
copy. Final breakdown: ~93 % LU factor, ~3 % expr, ~4 % load — the next
lever at this point is a sparse/bandwidth-aware solve (open question
below), not per-iteration cost.

**Scaling measurement (2026-12-08, synthetic tube bench, release,
4 linear solves per run — input for the sparse-vs-dense question):**

| tubes | matrix n | wall min | factor share |
| --- | --- | --- | --- |
| 12 | 84 | 0.9 ms | 74 % |
| 48 | 336 | 14.5 ms | 93 % |
| 128 | 896 | 219 ms | 97 % |
| 256 | 1792 | 1979 ms | 99 % |

The growth is cubic-dominated (n ×2 ≈ wall ×9 from 128→256): the dense
O(n³) factorization is the ceiling, and at n ≥ ~900 it is effectively
the whole run.

**Reordering/sparse investigation (2026-12-08, analysis only — no code
change):**

1. **Reordering alone does not help the current solver.** `lu::factor`
   uses full max-in-column pivoting (`rgspice-core/src/lu.rs`): any row
   may pivot in any column, so elimination fills the entire lower
   triangle regardless of the original bandwidth. A bandwidth-reducing
   node reordering (RCM/GPS) only pays off combined with band-limited
   elimination (LAPACK `gbsv`-style) or sparse elimination — both change
   the numerical trajectory, so `.op` results would no longer be
   bit-identical (the R18 decisions' bit-identity guard would relax to
   "same converged solution within tolerance" — a decision, per
   `AGENTS.md`).
2. **KLU is the C-faithful sparse path.** ngspice itself solves with KLU
   and a fill-reducing ordering, and rgspice's refactor-along-stored-
   permutation protocol already mirrors KLU's reuse. Cost becomes
   O(nnz + fill) instead of O(n³) — the right lever for the cubic wall.
   Cost: a new dependency (KLU bindings / SuiteSparse — ask required per
   `AGENTS.md` "Dependencies") plus re-verification of the solver
   contract (exact-zero pivot rule, singularity semantics, refactor
   reuse).
3. **Size context.** At the sizes relevant today (Lumex ~100+ nodes;
   synthetic 48-tube n = 336 → 14.5 ms) dense is already far below the
   "< 1 s" target. The cubic wall only bites at n ≳ 900 (219 ms) and
   n = 1792 (~2 s). The decision therefore hinges on (a) a re-measure of
   the **real** Lumex netlist via `RGSPICE_BENCH_NETLIST` (companion
   fixture — not re-run since the optimizations) and (b) the future
   `.tran` goal (solve per time step, larger circuits).

**Real-netlist re-measure (2026-12-08, `lumex-bench.net` 59.5 KB from
the webspice generator, release, `RGSPICE_BENCH_NETLIST`):** wall min
**44.9 ms** (med 49.6, max 55.7), 381 waveforms, matrix `n = 123`, 144
linear solves; breakdown load 5 % / expr 45 % / factor 51 % — no longer
LU-dominated at this size (contrast the 93–99 % factor share at
n ≥ 336). That is ~97× faster than the 4.34 s pre-optimization baseline
and ~20× under the "< 1 s" target.

**Recommendation (resolved):** keep dense — the re-measure shows the
target reachable without KLU (44.9 ms ≪ 1 s at n = 123). KLU +
fill-reducing ordering remains the adopted path **if** `.tran` or
larger circuits show the cubic wall (n ≳ 900, see the scaling table)
become the binding constraint; reordering-then-dense stays pointless
with full pivoting (finding 1).

**Bench harness:** `rgspice-core/src/bench.rs` — ignored tests run via
`cargo test -p rgspice-core --release -- --ignored --nocapture bench_`.
`bench_netlist_file` reads `$RGSPICE_BENCH_NETLIST` (fixture protocol
for the companion); `bench_synth_tubes` generates a synthetic
MaxTubes-style circuit (`$RGSPICE_BENCH_TUBES`, default 48 instances)
and reports parse wall time, simulate wall min/med/max
(`$RGSPICE_BENCH_RUNS`, default 5), matrix size, solve count, and the
`#[cfg(test)]`-only `BenchCounters` breakdown (load/expr/factor).
`bench_regression_synth` (added 2026-12-08) asserts the synthetic
48-tube wall min stays under a generous budget — default 250 ms
(measured 17.4 ms on the profiling host, ~14× headroom), override
`$RGSPICE_BENCH_BUDGET_MS`. Wall-clock assertions are release-only by
design (the harness tests are `#[ignore]`d; debug timings are not
meaningful). Numerical identity of `.op` results stays guarded by the
existing exact-value tests (`t3_expr_*`, LU/MNA), not by the bench.

**Motivation:** the companion project's `.op` goal is a stepping stone to
`.tran`; transient analysis runs a Newton solve per time step, so the
current per-solve cost is a hard gate. Measured on `webspice/Lumex.asc`
(tube amp, 12 tube instances via MaxTubes.lib `TRIODE`/`E182CC` Koren
models, 210 subckt definitions inlined, ~58 KB netlist), native build,
same rgspice version as the WASM export (2026-12-07):

| Variant | Time | Outcome |
|---|---|---|
| Full circuit, debug build | 11.4 s | converged |
| Full circuit, release build | 4.34 s | converged |
| Parse only (210 subckt defs) + linear solve | 2.2 ms | — |
| Tube instances → resistors (nonlinear path off) | 2.2 ms | converged |
| `gminsteps=0 srcsteps=0` (no ladders) | 4.5 s | **not converged** in `itl1=100` |
| `itl1=5 itl2=5` | >13.5 min CPU, killed | ladder-retry explosion |

LTspice solves the same circuit in ~0.2 s. Parsing is not the bottleneck;
the nonlinear solve is: ~100 Newton iterations at ~44 ms each, plus
ladder passes.

**Evidence (structural):**

- `rgspice-core/src/lu.rs:1` — **dense** LU (`Vec<Vec<f64>>`) with full
  max-in-column pivoting: O(n³) per factorization. Lumex has ~100+ nodes
  (including subckt-internal ones), so every `factorize_and_solve`
  (`nonlinear.rs:1447`) pays a full dense solve. SPICE-class circuits are
  sparse; LTspice/ngspice use sparse solvers (KLU) with reordering.
- `nonlinear.rs:1490` `niiter` (up to `itl1`, default 100 per
  `options.rs:70`), `nonlinear.rs:1538` `dynamic_gmin` (factor retries with
  `factor^0.25` decay), `nonlinear.rs:1795` `ladders` (gmin then source
  ladders; the `itl1=5` run shows retries compound).
- Behavioral `VALUE={expr}` sources (R3: `LOG`/`EXP`/`PWR` per tube) are
  re-evaluated each iteration (`nonlinear.rs` `load_expressions`), adding cost per
  iteration on top of the linear algebra.

**Proposed scope (investigation first, no behavior change mandated):**

1. Profile the release build on the Lumex netlist: share of time in
   `lu::factor`/`lu::refactor` vs. expression evaluation vs. iteration
   count (instrument or `perf`/`cargo flamegraph`).
2. Sparse solve or bandwidth-aware reordering (the matrix is block-
   structured from subckt expansion; a node reordering may suffice before
   a full sparse solver).
3. Convergence strategy: better initial guess and/or source stepping as
   the default ladder path (LTspice converges in far fewer, cheaper
   iterations; ngspice's `.option srcsteps` exists but defaults to 1).
   Deliberate divergence from the C reference requires asking first
   (`AGENTS.md`).
4. Target: `.op` of the Lumex-class circuit well under 1 s native, so a
   `.tran` with hundreds of time steps stays interactive.

**Open questions (resolved 2026-12-08):** convergence defaults stay
C-faithful (user decision — faster per-iteration cost only). The
KLU-class sparse solver is out of scope for now: the real-Lumex
re-measure (44.9 ms, target ≪ 1 s) removes the trigger; it becomes the
next lever only if `.tran`/larger circuits hit the cubic wall.

**Tests:** benchmark harness implemented (see "Bench harness" above):
wall-clock regression assertion `bench_regression_synth` (generous
bound, release-only) so regressions are visible; existing `.op` results
stay numerically identical via the exact-value `t3_expr_*`/LU/MNA
tests (the bench prints, it does not assert values).

## R19 — `.tran` Tstep=0 rejected (LTspice allows it) (decision + feature)

**Status:** done (2026-12-11) — option (a), Tstep=0 accepted

**Evidence:** webspice user report (2026-12-10): the browser `.tran` run
of `webspice/Lumex.asc` (a working LTspice schematic) fails with
`simulation: TSTEP is invalid, must be greater than zero. (line 1634)`.
The schematic's directive (Lumex.asc:807) is `!.tran 0 5 4995m` —
Tstep=0, Tstop=5, Tstart=4.995 s. (The `.inc MaxTubes.lib` of the same
schematic is expanded inline by the companion generator, so the Tstep
error is the only one.)

**LTspice reference:** LTspice **accepts `Tstep = 0`**. LTspice help
(„.TRAN — Perform a Nonlinear Transient Analysis"): syntax
`.tran <Tstep> <Tstop> [Tstart [dTmax]] [modifiers]`; Tstep „is the
plotting increment for the waveforms but is also used as an initial
step-size guess. LTspice uses waveform compression, so this parameter is
of little value and **can be omitted or set to zero**." And: „If Tstart
or dTmax is specified, Tstep must be specified." — so `.tran 0 <Tstop>
<Tstart>` is the **standard LTspice pattern** (zero placeholder +
Tstart), exactly the Lumex form. Every LTspice schematic that saves data
only near the end of the run (`Tstart > 0`) carries it.

**C reference (checked 2026-12-10, `ngspice-ngspice/`):** ngspice
rejects `Tstep <= 0` — `TRANsetParm`
(`src/spicelib/analysis/transetp.c:32-39`, `TRAN_TSTEP`:
`value->rValue <= 0.0` → `errMsg = "TSTEP is invalid, must be greater
than zero."`, fallback `job->TRANstep = 1.0`, `E_PARMVAL`); `dot_tran`
(`src/spicelib/parser/inp2dot.c:424-425`) routes tstep through
`INPapName`, and the `GCA` macro
(`src/include/ngspice/inpmacs.h:26-31`) attaches the error to the card.
rgspice copies the check verbatim (`rgspice-core/src/parser/mod.rs:610-
615`; `netlist-subset.md` „S3 — grammar and validation", row
`Tstep <= 0`) — the rejection is C-faithful.

**The divergence:** LTspice accepts `Tstep = 0`; ngspice — and therefore
rgspice — rejects it. Real LTspice schematics use the
`.tran 0 <Tstop> <Tstart>` pattern, so such decks fail in
rgspice/webspice with a message that looks like a schematic error but is
not one under LTspice semantics.

**Options:**
- (a) **Accept `Tstep = 0` as „not specified"** (LTspice compat): treat
  0 like an absent Tstep and substitute an internal default (candidates:
  `Tstop/1000` — a sane plotting increment — or ngspice's own fallback
  `1.0`; the value feeds the initial step delta
  `delta₀ = min(Tstop/100, Tstep)/10` and the break points in
  `rgspice-core/src/nonlinear/tran.rs`, so the choice affects the time
  grid only mildly, not the converged solution). Deliberate divergence
  from C — requires a user decision (`AGENTS.md` „Boundaries"); contract
  update in `netlist-subset.md` „S3 — grammar and validation" + a
  divergence row, docs first.
- (b) **Keep the rejection** (C-faithful, status quo) and record the
  divergence; the companion documents the workaround (rewrite
  `.tran 0 <Tstop> <Tstart>` as `.tran <Tstop/1000> <Tstop> <Tstart>`).

**Decision (2026-12-11, user):** option (a) — accept `Tstep = 0` as
„not specified" and substitute the internal default `Tstop/1000` (the
first candidate of this entry). Implemented in `rgspice-core/src/parser/mod.rs`:
the substitution runs after the negative-Tstep and Tstop checks, so a
negative `Tstep` keeps the C message `TSTEP is invalid, must be greater
than zero.` Divergence D10 recorded in `netlist-subset.md` "S3 —
divergences"; grammar/validation table and test table updated; `spec.md`
`.tran` rows synced. Test `tran_tstep_zero_default` (#21); the zero case
of `tran_validation_errors` replaced by a negative-Tstep case.

**Tests (if (a)):** failing test first: `.tran 0 5 4.995` parses and
runs (result with time stamps, Tstart gating unchanged); negative Tstep
still errors; existing `.tran` validation tests unchanged.

## R20 — `.tran` timestep collapse on stiff high-inductance circuits (Lumex.asc)

**Status:** done (2026-12-11). The sticky-`eval_error` half is fixed
(see "Root cause"/"Fix"); the stiff-deck half is fixed by applying
`Rser` in `.tran` (see "Stiff-deck root cause + fix" below) — the
Lumex windings carry `Rser=10` and the k=1 push-pull differential mode
needs that winding resistance. `.options method=gear` (GEAR/BDF)
remains implemented as a damping option (it delays the pre-fix
collapse: 0.2924 → 0.4839 s). The remaining trap collapse on the full
deck is a solver limitation on a **physical, drive-locked limit cycle**
(LTspice-confirmed on the driven deck — see the corrected "Resolution";
working configurations: `maxord=1` and `method=gear trtol=1`).

**Evidence:** webspice user report (2026-12-10): the browser `.tran` run of
`webspice/Lumex.asc` (tube amp: 6× 12AX7 preamp + 4× E182CC output stage,
MaxTubes.lib; output-transformer windings L1–L4 = 1600 H, L5/L6 = 1 H, all
`Rser=10`, `K1`/`K2` k=1) fails with
`timestep too small during '.tran' — circuit may be unstable or contain a
loop of ideal elements` (~8 s wall, full 1649-line deck,
`.tran 100u 5 4995m`). (The earlier `Tstep=0` rejection on the same
schematic is R19; the user's current directive is `100u`.)

**The circuit is valid — LTspice reference (2026-12-10):** LTspice XVII batch
(`XVIIx64.exe -b`) completes the same deck **both with and without** the `K`
lines: 68 s / 85 s, 6.7 M / 8.6 M Newton iterations, ~30 % step rejections,
effective average step 2–3 µs, „Direct Newton iteration for .op point
succeeded", method = modified trap. The schematic is neither unstable nor
corrupted.

**rgspice bisection (same deck, WASM build, 2026-12-10):**

- `.tran` parameters: Tstep 100µ/1m, Tstop 0.2/1/5 s, Tstart 0/4.995, `K`
  lines removed, k=0.999 — all fail identically → not directive-related.
- Circuit surgery: L1–L6 → 10 Ω resistors (K removed) → **OK** (400 s);
  output stage XV9–XV12 + L1–L6 + R46/47 + K removed → **OK** (156 s);
  C25/C26 (1000 µF cathode caps) removed → fails; feedback caps
  C9/C21/C24/C23 removed → fails; E182CC → 12AX7 swap → fails (271 s) →
  trigger = **any tube output stage driving the transformer windings**, not
  the E182CC model specifically, not the bypass/feedback caps.
- T-bisection (tstart=0, tstep=100µ): Tstop 0.005/0.01/0.02/0.05 s → **OK**
  (the 0.05 s run is fully finite, 1497 points); 0.1 s → fails →
  **late-onset divergence between ~50 and 100 ms** of simulated time, not a
  startup failure.
- `.options` levers (`.tran 100u 0.2 0`): `maxord=1` (BE), `trtol=1`,
  `trtol=70`, `itl4=500`, `reltol=0.01`, `abstol=1e-9`, `gmin=1e-10`,
  `chgtol=1e-12` — **all fail** (wall 3–271 s; some survive longer but none
  complete) → no tolerance/step-control lever mitigates.

**Waveform evidence (successful 0.05 s run):** all 381 waveforms finite;
`v(50)` (E182CC plate on the 1600 H winding) swings to **1608 V** (≈5× the
320 V B+, inductive kickback); `v(OUT1)`/`v(OUT2)` stay at 0 V — rgspice
never stamps `K` (below), so the secondary is decoupled and undriven.

**K note:** rgspice stamped `K` nowhere at the time of these runs (R11/R16:
validation-only, „expansion deferred with transient"), so all these runs
simulated the transformers **decoupled** — consistent with the K-removal
variant changing nothing in rgspice. LTspice stamps all couplings and the
deck succeeds with or without them, so the failure is not coupling-related.
(The missing `K` stamp was a separate gap for physically faithful
transformer runs — closed by R21, 2026-12-11.)

**Root cause (confirmed 2026-12-11):** rgspice's `eval_error` — set when
an expression source's `f` evaluation fails (e.g. `LOG` leaving its
domain on a Newton iterate) — was **sticky**: once set during a `.tran`
trial it was never cleared, so every later `niiter` returned `Singular`
instantly and the trial loop shrank `delta` until the two-strikes rule
fired the misleading `timestep too small`. C carries no such state:
`NIiter` returns a load error immediately (`niiter.c:74-84`) and
`dctran` retries from the accepted state (`dctran.c:806-834`,
NEWRETRY), so the next `NIiter` re-evaluates fresh — a transient domain
crossing recovers with a smaller step. Reproduced natively with a
synthetic stiff-L deck (1600 H winding kickback crossing a `LOG` domain
on one Newton iterate, accepted solution inside): pre-fix the deck ends
with the reported error; post-fix it completes.

**Fix (2026-12-11):** the `.tran` trial loop clears `eval_error` before
every trial (`tran.rs`) — each trial is a fresh `NIiter` (C-faithful).
The pre-tran op and the `.op` chain still return the evaluation error
directly. Contract: `netlist-subset.md` "S3 — step control" item 8;
regression test `tran_expr_domain_error_recovers` (required test #22).

**End-to-end verification (2026-12-11, webspice browser, wasm
`2d990bc7` = R19+R20+R21, SHA-256 hash-verified against the build):**
the full `Lumex.asc` deck (models inlined from the app model store:
`MaxTubes.lib` + `pot`/`pot_log`; the deck's seven `µ`-suffixed cap
values had to be repaired first — the committed file carried U+FFFD
replacement chars instead of `µ`, fixed to ASCII `u` in webspice):

- `.tran 0 5 4995m` (Tstep=0 → default `Tstop/1000` = 5 ms, R19):
  accepted, run starts, fails after 21.8 s wall with
  `timestep too small during '.tran'`.
- `.tran 100u 5 4995m` (the original R20 baseline directive): fails
  after 34.9 s wall — pre-fix the same deck failed in ~8 s, so the
  fix changes the trajectory, but the collapse remains.
- `.tran 100u 0.05 0`: **completes** (11.2 s) — unchanged vs. pre-fix.
- `.tran 100u 0.1 0`: fails after 11.0 s — the failure point is
  **unchanged** (between 0.05 s and 0.1 s of simulated time, exactly
  as in the pre-fix T-bisection).

Conclusion (at the time): the sticky-`eval_error` fix is necessary but
not sufficient for the real deck; the late-onset collapse is the deeper
mechanism recorded under "Mechanism" below. R20's sticky-`eval_error`
half was closed by that fix; its stiff-deck half was closed by the
`Rser`-in-`.tran` fix plus the corrected "Resolution" (the limit cycle
is physical; `maxord=1` and `method=gear trtol=1` complete in the
LTspice range). (R19 and R21 are unaffected by this result: Tstep=0 is
accepted in the browser; the `K` stamping is active in every run — R21
remains verified by its unit tests #23–25.)

**Mechanism (hypothesis at the time; confirmed by the Resolution
below):** the two-strikes rule (see
`netlist-subset.md` „S3 — step control", item 10) fires when
`delta ≤ delmin = 1e-11·maxStep = 1e-15 s` twice consecutively — an
11-orders-of-magnitude collapse from `delta₀ = 10 µs`, i.e. genuine
numerical breakdown, not „needs smaller steps". The late onset (~50–100 ms)
plus the 1608 V kickback suggests a growing oscillation/ringing in the
feedback amp that rgspice's step control cannot ride out, while LTspice
(modified trap + rejection policy) completes. Candidates: trap ringing
without the modified-trap damping (post-fix `maxord=1`/BE does complete —
see "Resolution"); Newton / expression breakdown on large swings (the
tube models' `VALUE=` sources use `log`/`exp`/`pwr`/`sqrt` —
overflow/NaN on extreme node voltages); flux-state scaling in `CKTterr`
(flux ~ 160 Wb on the 1600 H windings).

**Resolution (2026-12-11, corrected the same day — the first resolution
was based on an undriven reference):** the ≈1.6 kV ringing is
**physical dynamics, not numerical drift**. The first resolution compared
rgspice on the reconstruction deck `lumex-faithful-*.net` (V1 on line 1)
against an LTspice batch run of the same file — but LTspice treats line 1
as the title, so V1 was never simulated there: the „`v(50)` constant at
its 319.864 V op value" reference was an **undriven** circuit, while
rgspice (whose parser then simulated line-1 devices) ran the same file
**driven**. The comparison was invalid.

With the title-line convention restored (the real decks
`webspice/Lumex.net` and `lumex-bench.net` carry the title on line 1 and
`V1 IN 0 SINE(0 50m 1k)` on line 2; the driven probe decks add an
explicit title line above V1), LTspice shows the **same limit cycle as
rgspice**:

- driven 0.05 s: `v(50)` 17.5 ↔ 623.9 V (AVG 307.0), completes in 0.8 s.
- driven 1.0 s: `v(50)` 10.2 ↔ 631.4 V (AVG 316.9), completes in 14.6 s
  with 31 % step rejections (modified trap, 1.24 M iterations).

The circuit is a drive-locked relaxation limit cycle (~1 ms — the 1 kHz
drive period) of the tube output stage into the 1600 H windings. rgspice's
trap collapse at t ≈ 0.2924 s is therefore a **solver limitation on a
physical, drive-locked limit cycle**: the non-dissipative trapezoid rings
on the stiff K-coupled windings, the tube `VALUE=` expressions overflow on
the swings, and the two-strikes rule fires `timestep too small`. LTspice
rides the same cycle out with its rejection policy (~31 % of trials
rejected). (Platform note: the wasm browser run collapsed between 0.05 and
0.1 s, the native run at 0.2924 s — the same mechanism, different
trajectory.)

- **Modified trap is not a fix**: LTspice's "modified trap" is pure
  output post-processing (LTspice XVII help, `integration_method_issues`:
  the waveform is "identical to trap, except for an additional
  post-processing") — it cannot fix a simulation-level collapse. (The
  earlier reading of the LTspice probes — "the real circuit simply sits
  still, the failure was numerical, not physical" — came from the
  undriven reconstruction deck and is retracted: on the driven deck
  LTspice oscillates in the same limit cycle as rgspice, see
  "Resolution" above.)
- **Fix: `.options method=gear`** (user decision 2026-12-11): ngspice's
  GEAR/BDF corrector as the solver-level damping scheme — BDF2 is
  L-stable and damps the kickback ringing that the non-dissipative
  trapezoid preserves. On the Lumex deck gear alone only delays the
  collapse (0.2924 → 0.4839 s); `method=gear trtol=1` completes the
  full 1.0 s in the LTspice limit-cycle range (see the
  native-verification bullet below). C-faithful port (contract:
  `netlist-subset.md`,
  "S3 — …"; changelog: `documentation.md`): `method` option
  (`cktsopt.c:141-146`, default trap), GEAR corrector coefficients
  (`nicomcof.c:52-116`), GEAR integration (`niinteg.c:42-64`), GEAR
  truncation (`cktterr.c:60-76`). Order 1 reduces to backward Euler
  (bit-identical to trap order 1); the order-raise path reaches order 2
  (BDF2) at most. Recorded divergence: `trap`/`gear` matched
  case-insensitively (C is case-sensitive; `netlist-subset.md`,
  "S3 — `.options` additions").
- **Native verification (2026-12-11, release build, all runs on
  `lumex-faithful-1.net` + `.tran 100u 1 0`):**
  - plain trap: collapses at t ≈ 0.2924 s (two-strikes after the
    `VALUE=` expressions overflow on the kickback swings).
  - `method=gear` (default `trtol=7`): **delays but does not prevent**
    the collapse — t ≈ 0.4839 s after 44 200 accepted steps (182.8 s
    wall). Gear passes cleanly through the trap collapse region; the
    collapse is a single over-large trial (delta grown from ~1e-5 to
    9.5e-5) that lands the Newton iterate inside the Koren `EXP`
    overflow (deck line 1405), `eval_err=inf` → divergence →
    two-strikes. Same mechanism as trap, later onset.
  - `method=gear trtol=1` (conservative truncation control,
    C-faithful, no code change): **completes the full 1.0 s** (787.3 s
    wall, 263 308 dumped points) in the LTspice limit-cycle range (see
    the trajectory check below).
  - Op-point comparison: rgspice `.op` gives `v(50)` = 319.863846 V vs
    LTspice 319.864 V (and `v(1)` = 180.338457 vs 180.338) — the
    starting point is correct. (The LTspice transient probe used here
    ran the **undriven** reconstruction deck — V1 on line 1 is its
    title — so its „`v(50)` constant over 1.0 s" says nothing about the
    driven circuit; see "Resolution".)
  - **Trajectory check (corrected):** the `gear trtol=1` run completes
    the full 1.0 s with `v(50)` swinging 10.2 → 631.4 V (ending at
    39.6 V) and `v(1)` swinging 174.3 → 182.7 V. Against the **driven**
    LTspice reference (limit cycle 10.2 ↔ 631.4 V, AVG 316.9) this is
    the **same range** — the earlier „diverges from the physical
    reference" verdict compared against the undriven run and is
    retracted. `method=gear trtol=1` is a working configuration for
    this deck; plain trap remains the only configuration that collapses
    (the levers below were all tested against the collapse, not the
    limit cycle). The browser run was not re-verified (no wasm build in
    this session).
  - **Trap-robustness levers (post-fix):** none of the tested trap
    variants survives the deck — `xmu` theta damping (`xmu=0`,
    `xmu=0.49`; affects trap order 2 only) collapses identically;
    conservative truncation control (`trtol=1`) collapses after 367 s
    wall (vs 69 s for the default trap); and the pre-fix step-control
    bisection (`trtol=1/70`, `itl4=500`, `reltol=0.01`, `abstol=1e-9`,
    `gmin=1e-10`, `chgtol=1e-12`) found no completing option. Backward
    Euler (`maxord=1`) completes the full 1.0 s (1095 s wall) with
    `v(50)` 10.3 ↔ 631 V — same range as the LTspice cycle, mean 273 vs
    317 V (BE's numerical diffusion damps the cycle somewhat). Working
    configurations: `maxord=1` and `method=gear trtol=1`; plain trap
    cannot ride the physical limit cycle.
- **Tests:** required test cases #26–27 in `netlist-subset.md`:
  `tran_gear_order2_matches_bdf2` (BDF2 self-consistency at the sample
  points + gear order 1 ≡ trap order 1) and
  `tran_gear_damps_stiff_ringing` (the linearized mechanism: trap rings
  at full amplitude to the end, gear settles at the DC point). The
  existing `.tran` tests are unchanged.

**Stiff-deck root cause + fix (2026-12-11, user decision):** `Rser` on
`L` lines was applied in `.op` only (R15) — `.tran` silently ignored it
(`IndState` had no `rser` field; the companion stamp was
`req = ag[0]·L`). At k=1 the push-pull differential mode (i1 = −i2)
sees `L − M = 0` inductance; without the winding resistance the MNA
matrix is near-singular (a pivot below any physical scale but above
the absolute `pivtol` = 1e-13, accepted by `lu.rs`) → growing error
each step → the tube `VALUE=` expressions overflow → two-strikes
`timestep too small`. LTspice applies `Rser=10` and is stable.

Bisection on the reduced deck (2× E182CC push-pull pair, shared
cathode, `K1 L1 L2 L5 1` k=1, `.tran 100u 0.5 0`):

| deck | k | series R | rgspice | LTspice |
| --- | --- | --- | --- | --- |
| pair2-nok | — | — | stable | — |
| pair2-k0999 | 0.999 | `Rser=10` ignored | stable | stable |
| pair2-k | 1 | `Rser=10` ignored | collapse | stable |
| pair2-k-rser-explicit | 1 | explicit 10 Ω | stable | — |

(The k=0.999 differential mode sees `L − M = 1.6 H` — small but not
zero — hence stable even without `Rser`. The K-stamp itself was audited
C-faithful against `indload.c`/`niinteg.c`/`muttemp.c`: flux seed,
off-diagonal `−M·ag[0]`, and trap/gear `req`/`veq` all match;
`muttemp.c`'s Cholesky explicitly tolerates all-|K|=1 systems;
`INDm` defaults to 1.0, `indtemp.c:51`.)

**Fix:** `IndState` carries `rser`; the `.tran` companion stamp becomes
`req = ag[0]·L + Rser` (`veq` unchanged — an explicit series resistor is
a plain conductance, so the series combination just adds `Rser` to the
companion conductance; identical to an explicit split node, matching
the `.op` Rser stamp). Contract: `netlist-subset.md` R15 scope
extension + "S3 — integration"; `spec.md` `L` row; changelog
`documentation.md`. Test: `rser_tran_matches_explicit_series`
(required test #9, R15 table).

## R21 — `K` mutual inductance stamping in `.tran` (feature, R11/R16 follow-up)

**Status:** done (2026-12-11) — C-faithful stamping of the pairwise
coupled-inductor relation in `.tran` loads; `.op`/pre-tran unchanged.

**Evidence:** the `Lumex.asc` deck couples the output-transformer windings
via `K1 L1 L2 L5 1` / `K2 L3 L4 L6 1` (k=1), but rgspice stamped `K`
nowhere (`mna.rs` `Mutual(_) => {}`; R11/R16 recorded the stamp as „deferred
with transient"), so the secondary side simulated undriven (`v(OUT1)`/
`v(OUT2) = 0` in the R20 0.05 s run) — not physically faithful for any
transformer deck.

**Decisions / implementation (no C divergence — C is the model):**
- Pairwise expansion at `.tran` run build (`TranRun::new`): `K<name> <L1>
  … <Ln> <k>` → all unordered pairs `(i<j)`, each `M = k·√(|Li·Lj|)` (C
  `inpcom.c:7124-7161` expansion, `muttemp.c:56` `MUTfactor`). The parse-time
  data model (`Mutual.inds` as-is, R16) is unchanged.
- Per `.tran` load (`tran.rs::load_hook`): off-diagonal stamp
  `A[br1][br2] −= M·ag[0]`, `A[br2][br1] −= M·ag[0]` (C `indload.c:80-81`),
  and the mutual flux seed `flux_i += M·rhs_old[br_other]` (C
  `indload.c:71-77`; uic first-step window: partner `initCond`, always 0 in
  rgspice). `.op` and the pre-tran op stay stamp-free (C `CKTag[0]` = 0
  there; `mna.rs` unchanged).
- Duplicate pairs across K lines add (C warns; rgspice stays silent per the
  R11 decision that C's warning-only checks do not apply). References resolve
  by device name (post-flattening, like the R11 post-pass); an unresolvable
  name is skipped defensively — the post-pass rejects such decks before the
  solve anyway.

**Contract:** `netlist-subset.md` „S3 — mutual inductance (`K`) stamp";
R11/R16 sections updated. **Tests:** S3 required cases #23–#25
(`tran_mutual_series_rl_analytic`, `tran_mutual_multi_line_pairwise`,
`tran_mutual_couples_secondary`) in `rgspice-core/src/tests/tran.rs`.

**Follow-up (not done):** end-to-end Lumex verification still pending (the
companion fixture is not in the repo; see R20 status).

## R22 - `.tran` progress callback (`simulate_with_progress`) (feature)

**Status:** done (2026-12-11) - option (a) of the webspice progress-mechanism
discussion: an observability callback in the blocking one-shot API.

**Evidence / motivation:** webspice runs `.tran` simulations in a Web
Worker and could only show a wall-clock timer plus an indeterminate bar;
the simulated time was invisible to the consumer while a long transient
run blocks inside `simulate`. LTspice itself shows the simulated time,
not a step count (the total step count is unknown up front because of
the adaptive step control).

**Decision (2026-12-11, user):** option (a) - a throttled progress
callback on the existing blocking API; option (b) - a step-driven API
enabling cancellation - deferred (recorded as R23, open).

**Implementation:** `rgspice_core::simulate_with_progress(input,
&mut dyn FnMut(TranProgress))` (re-exported from `rgspice-sim`).
`TranProgress { time, tstop, points }`; first sample at t = 0 (consumer
learns `Tstop` before the first step, also with `uic`), further samples
throttled to >=1 % of `Tstop` simulated-time advance (<=101 samples per
run). `.op` never fires; the callback cannot abort the run. Plumbing:
`op::solve` and `nonlinear::tran::run` take an optional progress
callback; the throttle site is the nextTime/trial loop head in
`tran.rs`.

**Contract:** `netlist-subset.md` "R22 — `.tran` progress callback"
(incl. the 4 required test cases); `spec.md` "Public API" synced.

**Tests:** `tran_progress_monotonic_bounded`,
`tran_progress_op_never_fires`, `tran_progress_parse_error_no_call`,
`tran_progress_error_mid_run` in `rgspice-core/src/tests/tran.rs`;
facade smoke test in `rgspice-sim`.

## R23 - Step-driven `.tran` API with cancellation (feature, after R22)

**Status:** open

**Motivation:** R22 (option a) gives progress but no cancellation: a
long or runaway `.tran` (e.g. the R20 timestep-collapse class of
circuits) blocks the caller until the error fires. webspice wants a
"stop" button; more generally, incremental/consumable results (stream
timepoints as they are accepted) would help large decks.

**Proposed scope (option b, deferred by the user 2026-12-11):** a
step-driven public API, e.g. `TranRunner::new(&Circuit)` /
`step(&mut self) -> Result<Option<TranSnapshot>>` plus a
`cancel()`/drop-based abort, so the caller controls when the solver
advances. Design questions to settle first: snapshot ownership
(copy-on-accept vs. handle), error surfacing per step (the two-strikes
`timestep too small`), and how the pre-tran op / `.ic` seeding fits
the incremental protocol.

**Gate:** none; independent follow-up on R22. Consumer need: webspice
progress UI + cancellation (webspice task 50 uses R22 for now).

## R24 — Ride the stiff high-inductance limit cycle in `.tran` with default options (Lumex class)

**Status:** open (2026-12-11). User request (via webspice, 2026-12-11):
the full `Lumex.asc` deck must simulate to completion **with default
options** (plain trap, no `.options` line) at LTspice-like wall time.
The user's latest run (default options, `!.tran 0 5 4995m`) fails after
18.5 s wall with `timestep too small during '.tran'`.

**Do not re-open R20.** R20 (done, 2026-12-11) already closed:
- the sticky `eval_error` (fresh `NIiter` per trial; `bec4610`),
- `Rser` applied in `.tran` (the k=1 differential mode needs the winding
  resistance; `fc49474`),
- `K` stamping (R21) and `Tstep=0` acceptance (R19),
- the diagnosis: the ≈1.6 kV ringing is a **physical, drive-locked limit
  cycle** (~1 ms — the 1 kHz drive period) of the tube output stage into
  the 1600 H windings; plain trap is a solver limitation on it; LTspice
  rides the same cycle with ~31 % step rejections (LTspice's "modified
  trap" is output post-processing only, not a fix).

R20's working configurations complete the deck but are not
"like LTspice": `maxord=1` (backward Euler) needs 1095 s wall per 1.0 s
simulated, `method=gear trtol=1` 787.3 s — the user's deck has
`Tstop=5`, so hours. Every tested `.options` lever fails under plain
trap (R20 "Trap-robustness levers": `trtol=1`/`70`, `itl4=500`,
`reltol=0.01`, `abstol=1e-9`, `gmin=1e-10`, `chgtol=1e-12`, `xmu`).

**Goal / acceptance:** the full Lumex deck (Tstop=5) completes with
**default options** at native wall time in the LTspice range (~68–85 s
for the full deck, per the R20 LTspice batch reference), and the
trajectory stays in the driven limit-cycle range (see "Verification
plan").

**Fixture:** `rgspice-core/tests/fixtures/lumex-bench.net` (copied
2026-12-11 from webspice `target/tmp/lumex-bench.net`; 59 584 bytes,
1653 lines, CRLF — keep byte-identical): the Lumex deck with all models
inlined (MaxTubes.lib tube models + pot/pot_log). Line 1 is a `*`
comment title, line 2 is the drive `V1 IN 0 SINE(0 50m 1k)` — the
correct driven layout (title-line convention, `fc49474`; the
undriven-comparison mistake is recorded in R20 "Resolution" — never
compare against an undriven run again). The fixture carries **no
`.tran` line** (webspice appends the directive from the schematic);
tests must add one, e. g. `.tran 100u 1 0` for the R20 baseline
comparison. The seven `µ` suffixes (U+00B5; cap values `1µ`/`22µ`/
`1000µ`) are valid — rgspice maps `µ` to 1e-6 (`value.rs`).

**Mechanism (summary — full evidence in R20):**
- The tube `VALUE=` expressions (Koren, `EXP`) overflow when the
  kickback swing lands a Newton iterate outside their domain (deck line
  1405); `eval_err=inf` → divergence.
- The collapse is triggered by a single over-large trial: `delta` grown
  from ~1e-5 to 9.5e-5 (gear run) lands inside the `EXP` overflow → the
  two-strikes rule (`delta ≤ delmin = 1e-11·maxStep`,
  `netlist-subset.md` "S3 — step control" item 10) fires
  `timestep too small`.
- The non-dissipative trapezoid preserves the stiff K-coupled winding
  ringing; flux ~160 Wb on the 1600 H windings.
- Platform note: the wasm/browser run collapsed between 0.05 and 0.1 s,
  the native run at t ≈ 0.2924 s — same mechanism, different trajectory.

**C-baseline status (2026-12-11 — root cause of the C-vs-rgspice
divergence confirmed; earlier C comparisons invalid):** ngspice 47 was
built out-of-tree (MSVC 2022, dense default solver) and batch runs on
the fixture deck completed (`Tstop` 0.29/1/5) — but they simulated the
**wrong circuit**:
- ngspice's default parser reads mid-number suffixes by **dropping the
  trailing digit**: `1k5` = 1000, `2k7` = 2000, `4k7` = 4000
  (`INPevaluate`, `inpeval.c:143-203` — no digit handling after the
  scale-factor switch). Only `newcompat.lt` selects
  `INPevaluateRKM_R` (`inpeval.c:209`; "read a digit after multiplier"
  block `:428-437`), which yields the LTspice value `1k5` = 1500
  (`inp2r.c:81-85`; same pattern for C/L at `inp2c.c:74`/`inp2l.c:73`).
- `newcompat.lt` defaults to FALSE (`inpcompat.c:67`) and is only set
  via `ngbehavior` containing `lt`, `.incpslt`, or a pslt include
  (`inpcom.c:1533-1558`) — the fixture carries no `.option` lines.
- The fixture uses mid-number values on exactly nine resistors (R3/R23
  `2k7`, R8/R13/R14/R26/R35 `1k5`, R21/R22 `4k7`) — including the
  B1→B2→B3 supply chain and every cathode bias. rgspice parses them
  LTspice-faithfully (`1k5` = 1500, `spec.md` "Numeric values", the
  R13/R14 user decisions) → the two simulators ran **different
  circuits**: 19/90 nodes |diff| > 0.5 V at the op point, KCL-verified
  (e.g. C's R14 behaves as 1000 Ω: plate current through the 100 k
  resistor equals `v(V1a_K)/1000` exactly). The earlier "C completes
  while rgspice collapses" comparison was apples-to-oranges.
- rgspice needs **no change** — its semantics match LTspice and
  ngspice-in-lt-mode (documented divergence). The C baseline deck must
  normalize the nine values first (1k5→1500, 2k7→2700, 4k7→4700; a
  full value-token scan finds no other divergent form — the remaining
  hits are subcircuit names like `6N6P`/`12U7` or already-agreeing
  forms).
- The seven `µ` cap values need **no** normalization: ngspice
  pre-translates the micro sign to `u` while reading the deck
  (`utf8_check`, `inpcom.c:9975-9991` — both the ANSI 0xB5 and the
  UTF-8 0xC2 0xB5 forms), and rgspice maps `µ` to 1e-6 (`value.rs`) —
  verified equal waveforms for `1µ`/`1e-6`/`1u` in the built ngspice.
  Trailing-letter forms (`0.33PF`, `320V`, `2KOHM`) and `1e12`/`1Meg`
  likewise parse identically (R13/R14 decisions).
- R20's LTspice baselines (~31 % step rejections, 6.7M/8.6M Newton
  iterations, avg step 2–3 µs) ran on the correct circuit (LTspice
  parses `1k5` = 1500) and stay valid as the physical reference.

**Verdict (2026-12-11 — corrected-C baseline complete; C completes):**
- Normalized decks (`build-c-deck.ps1` step 5: 1k5→1500, 2k7→2700,
  4k7→4700, exactly 9 replacements, else throw; InvariantCulture):
  `lumex-c-029n.net` (Tstop=0.29, all 120 v() terms) and
  `lumex-c-5n.net` (Tstop=5, `.print tran v(v9_p)`).
- Corrected-C **completes**: Tstop=0.29 in 8.79 s wall (exit 0);
  Tstop=5 in **64.33 s wall** (62.95 s analysis, 101 235 rows,
  exit 0) — at/below the LTspice band (~68–85 s).
- Op point: **exact match** with rgspice — 90 comparable nodes,
  max |diff| 0.000482 V (print precision); v1a_p = 180.338,
  v1a_k = 1.27897, b3 = 265.603, v9_p = 319.864.
- Trajectory over [0, 0.29]: **same limit-cycle attractor** —
  v9_p C 13.45↔627.40 vs R 13.99↔627.12 (mean 302.1 vs 292.0);
  v10_p/v11_p/v12_p envelopes within ~1 %; both locked to the 1 kHz
  drive (C: 290 rising edges / 0.29 s = 1.000 ms; R: median gap
  1.000 ms, 4 of 291 gaps outside ±0.2 ms). Point-wise diffs are
  phase drift from accumulated numerical noise: best lag wanders
  non-monotonically ±0.6 ms (chaotic wander, not a frequency offset),
  RMS 2.1–5.2 V on a ~600 V swing (0.35–0.86 %).
- Corrected-C 5 s v9_p: 8.44↔633.27 V, AVG 302.3 (305.3 over the
  last 1 s) vs the LTspice reference 10.2↔631.4 / AVG 316.9
  (driven-1.0-s window) — amplitude within ~2 V, mean window-dependent.
- **Conclusion per the decision rule above ("if ngspice completes the
  deck, port the behavior C-faithfully"):** the R24 fix is C-faithful
  transient-robustness work, not a deliberate divergence. Candidate
  approach 5 (automatic gear/BE fallback) is **not needed**. rgspice's
  collapse at t ≈ 0.29238 is a robustness gap in rgspice's step
  control / rejection / overflow handling relative to C on the same
  dynamics.
- Next: compare C's `cktterr.c` step/truncation control, `dctran.c`
  rejection policy (NEWRETRY/`itl4`), and `niiter.c` overflow recovery
  against rgspice `tran.rs`/`solver.rs`, and close the gap.

**Candidate approaches (candidates, not decisions):**
1. Step-growth / truncation control (C `cktterr.c`): prevent the
   over-large trial after a rejection (the gear run shows `delta`
   growing 10× into the overflow). Note: conservative truncation
   control alone (`trtol=1`) still collapses under trap (R20: 367 s
   wall) — not sufficient by itself.
2. Rejection policy vs. the two-strikes rule: LTspice survives ~31 %
   rejections; check what ngspice's `dctran` does (NEWRETRY, `itl4`)
   and whether rgspice's two-strikes is stricter than C.
3. Expression-overflow handling: clamp/saturate the tube `EXP` domain,
   or improve Newton recovery on `inf`/NaN iterates (C behavior on
   domain crossings — `niiter.c`/`dctran.c`).
4. Flux-state scaling in `CKTterr` (error estimates on ~160 Wb fluxes).
5. Product-level fallback: detect repeated overflow divergence and
   switch to gear/BE automatically (the working R20 configurations).
   This is a deliberate divergence from C — it requires a documented
   user decision per `AGENTS.md` before implementation.

**First cheap step (before any solver work — done 2026-12-11):**
run the C ngspice batch on the fixture (`ngspice-ngspice/`, read-only
reference) — rgspice is a port of ngspice, so its behavior on this deck
is the C-fidelity reference. If ngspice completes the deck, port the
behavior C-faithfully; if ngspice collapses too, any fix is a deliberate
divergence and needs the documented user decision above. (LTspice is
the physical/behavioral benchmark only — never the C reference.)
Status: completed on the **normalized** deck (first runs on the
un-normalized deck were the wrong circuit — see "C-baseline status").
Corrected-C completes Tstop=5; verdict and numbers in "Verdict" above:
port C-faithfully.

**Reproduction pitfalls:**
- The user's real deck (`webspice/Lumex.asc`, 1649 lines) is not in the
  rgspice repo (local/git-ignored in webspice); use the fixture or the
  reconstruction deck `lumex-faithful-*.net` from the R20 session (may
  be lost; rebuild per R20 if needed: 2× E182CC push-pull, shared
  cathode, `K1 L1 L2 L5 1`, `.tran 100u 1 0`).
- Title line: rgspice `fc49474` drops the first physical line as title
  unless it starts with `.` — driven decks need the title on line 1 and
  `V1 IN 0 SINE(0 50m 1k)` on line 2 (the fixture has this layout).
- `Rser=10` on the windings is required (k=1 differential mode; R20
  stiff-deck fix) — the fixture carries it.
- Mid-number suffixes: ngspice's default parse drops the trailing digit
  (`1k5` = 1000), rgspice/LTspice give 1500 — any C baseline deck must
  normalize the nine fixture resistors first (see "C-baseline status").
- Baselines to reproduce (native release build, R20): plain trap
  collapses at t ≈ 0.2924 s; `method=gear` 0.4839 s; `method=gear
  trtol=1` completes 1.0 s in 787.3 s; `maxord=1` completes in 1095 s.
- Op point (the correct starting point): rgspice `v(50)` = 319.863846 V
  vs LTspice 319.864 V; `v(1)` = 180.338457 vs 180.338.

**Verification plan (for the eventual fix):**
- Native release build; the full deck (fixture + `.tran` with Tstop=5,
  or the user directive `.tran 0 5 4995m`) completes with **default
  options**; wall time in the LTspice range (~68–85 s).
- Trajectory check against the driven LTspice reference: `v(50)` limit
  cycle 10.2 ↔ 631.4 V (AVG 316.9 over the driven 1.0 s); op point as
  above.
- Regression: the existing `.tran` tests — required cases #22
  (expression-domain recovery), #23–25 (`K` stamp), #26–27 (gear) —
  plus `rser_tran_matches_explicit_series`.
- Browser end-to-end via webspice: `cargo update -p rgspice-sim` +
  `npm run build-wasm` in `web/`, then the user deck `!.tran 0 5 4995m`
  (a webspice task; note the wasm/native trajectory difference).
- New required test case (per `AGENTS.md`: new behavior requires a
  test): a small **synthetic** stiff limit-cycle deck (R20-style
  stiff-L + `VALUE=` overflow) that completes with default options. The
  59.6 KB Lumex fixture stays an external end-to-end benchmark, not a
  unit-test fixture.

**Gate:** none; independent of R23.

## Suggested ordering

0. ~~R8 (JFET support)~~ — done 2026-12-05 (level-1 scope, decisions
   (a)–(d) as recorded in the R8 section).
1. ~~R1 (small bug fix, independent)~~ — done 2026-12-04.
2. ~~R13 (small decision + feature; trailing unit suffix `320V` — blocks the
   webspice Lumex repro).~~ — done 2026-12-06.
3. ~~R14 (small C-fidelity fix; lowercase `g`/`t` suffixes — blocks the
   webspice Lumex repro alongside R13).~~ — done 2026-12-06.
4. ~~R16 (small parser extension; multi-inductor `K` lines — blocks the
   webspice Lumex repro).~~ — done 2026-12-06.
5. ~~R15 (decision + feature; `Rser=` on `L` lines — blocks the webspice
   Lumex repro).~~ — done 2026-12-06 (stamp variant).
6. ~~R9 (off-diode `.op` convergence bug)~~ — done 2026-12-06 (decision (a):
   C-faithful FLOAT+off rhsOld path; the off audit (b) stays a follow-up).
7. R2 + R5 (naming/parameter semantics — one decision round against the C
   reference, both affect T1b behavior).
8. R4 (decision: stage vs. upstream inlining).
9. R3 (largest; contract in `netlist-subset.md` first, then implementation;
   gate for the tube goal).
10. R6 (gate for webspice hierarchical block symbols; builds on R3/R5).
11. ~~R17 (subcircuit pin currents in `.op` results — report
    fidelity for the webspice operating-point report; independent,
    no gate on R3/R6).~~ — done 2026-12-08 (open question on shared
    pin nets: see the R17 entry).
12. ~~R18 (`.op` solver performance — profile first; gate for the future
    `.tran` goal in the companion project).~~ — done 2026-12-08
    (Jacobian cache + flat matrix + bench harness; real-Lumex
    re-measure 44.9 ms, target met; KLU deferred to a `.tran`-gated
    decision — see the R18 entry).
13. R19 (decision: `.tran` Tstep=0 — LTspice allows it, ngspice/rgspice
    reject it; option (a) accept as „not specified" vs. (b) keep +
    document the divergence; blocks LTspice decks with `Tstart > 0`).
14. ~~R20 (`.tran` timestep collapse on stiff high-inductance circuits —
    the Lumex deck is the repro)~~ — done 2026-12-11: sticky-`eval_error`
    half fixed; stiff-deck half fixed by applying `Rser` in `.tran`
    (k=1 differential mode needs the winding resistance — see the R20
    entry).
15. ~~R21 (`K` mutual inductance stamping in `.tran` - R11/R16 follow-up,
    needed for physically faithful transformer runs)~~ - done 2026-12-11
    (see the R21 entry).
16. ~~R22 (`.tran` progress callback - webspice progress-mechanism
    option a)~~ - done 2026-12-11 (see the R22 entry).
17. R23 (step-driven `.tran` API with cancellation - option b, deferred;
    unblocks a webspice "stop" button and streamed results).
18. R24 (ride the stiff high-inductance limit cycle with default options
    - Lumex class; user priority 2026-12-11: the deck must complete like
    LTspice; C-reference run on the fixture first, solver work after).