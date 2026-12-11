//! Parsed netlist data model. The grammar is normative
//! in `docs/netlist-subset.md`; semantics are C-verified against
//! `ngspice-ngspice/`.

use crate::expression;
use crate::options::Options;

/// The kind of a linear element (device prefix).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementKind {
    /// Resistor (`R`).
    R,
    /// Capacitor (`C`); open circuit in `.op`.
    C,
    /// Inductor (`L`); short circuit with a free branch current in `.op`.
    L,
    /// Ideal voltage source (`V`); adds a branch-current unknown.
    V,
    /// Ideal current source (`I`); rhs injection only.
    I,
}

impl ElementKind {
    /// The human noun used in value-validation error messages.
    pub fn noun(self) -> &'static str {
        match self {
            ElementKind::R => "resistance",
            ElementKind::C => "capacitance",
            ElementKind::L => "inductance",
            ElementKind::V => "voltage",
            ElementKind::I => "current",
        }
    }
}

/// One linear element (device) of the netlist, fully validated.
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    /// Device name as written (unique across the netlist).
    pub name: String,
    /// Element kind.
    pub kind: ElementKind,
    /// Positive terminal `a`; the reference node is stored as `0`.
    pub node_a: NodeRef,
    /// Negative terminal `b`; the reference node is stored as `0`.
    pub node_b: NodeRef,
    /// Value: ohms for `R`, farads for `C`, henries for `L`, volts for `V`,
    /// amperes for `I`. Always > 0 and finite.
    pub value: f64,
    /// The `AC <v>` value, if present; parsed but ignored in `.op`.
    pub ac: Option<f64>,
    /// Series resistance `Rser=<R>` on an `L` line (LTspice-specific);
    /// `None` for every other kind. Always finite and >= 0; `Some(0)` is a
    /// no-op. In `.op` the branch row becomes `v(a) - v(b) = rser * i`.
    pub rser: Option<f64>,
    /// The transient source function (`PULSE`/`SINE`/`EXP`/`PWL`/`SFFM`/
    /// `AM`) of a `V`/`I` source, if the value spec carried one; `None` for
    /// every other kind and for plain values. Used only by the `.tran`
    /// driver (evaluated at the current time); `.op` uses [`Self::value`].
    pub func: Option<SourceFunc>,
}

/// A node reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeRef {
    /// The reference node (`0` or the alias `gnd`).
    Ground,
    /// A named node, validated against the grammar in the docs.
    Named(String),
}

/// A diode instance (fully validated; the model defaults of this instance's
/// model are already resolved into the fields below).
#[derive(Debug, Clone, PartialEq)]
pub struct Diode {
    /// Device name as written (unique across the netlist).
    pub name: String,
    /// Anode (pos).
    pub node_pos: NodeRef,
    /// Cathode (neg).
    pub node_neg: NodeRef,
    /// Name of the declared diode model.
    pub model: String,
    /// Instance area: leading value or `area=`, else the model's `area`.
    pub area: f64,
    /// Instance multiplier (`m=`); 1 unless given; reset to 1 (with a
    /// warning) when `<= 0`.
    pub m: f64,
    /// `ic=` (instance or model default); ignored in plain `.op`.
    pub ic: Option<f64>,
    /// `off` flag (instance or model default).
    pub off: bool,
}

/// A BJT instance (fully validated; the model defaults of this instance's
/// model are already resolved into the fields below).
#[derive(Debug, Clone, PartialEq)]
pub struct Bjt {
    /// Device name as written (unique across the netlist).
    pub name: String,
    /// Base node.
    pub node_base: NodeRef,
    /// Collector node.
    pub node_col: NodeRef,
    /// Emitter node.
    pub node_emit: NodeRef,
    /// Substrate node (`Ground` when absent).
    pub node_subst: NodeRef,
    /// Name of the declared BJT model.
    pub model: String,
    /// Instance area: leading value or `area=`, else the model default (or
    /// 1).
    pub area: f64,
    /// `areab` (explicit, else = area).
    pub areab: f64,
    /// `areac` (explicit, else = area).
    pub areac: f64,
    /// Instance multiplier (`m=`); 1 unless given.
    pub m: f64,
    /// `off` flag (instance or model default).
    pub off: bool,
    /// `ic=` (instance or model default); ignored in plain `.op`.
    pub ic: Option<f64>,
    /// `icvbe=` (instance or model default); ignored in plain `.op`.
    pub icvbe: Option<f64>,
    /// `icvce=` (instance or model default); ignored in plain `.op`.
    pub icvce: Option<f64>,
}

/// A JFET instance (fully validated; the model defaults of this instance's
/// model are already resolved into the fields below).
#[derive(Debug, Clone, PartialEq)]
pub struct Jfet {
    /// Device name as written (unique across the netlist).
    pub name: String,
    /// Drain node.
    pub node_drain: NodeRef,
    /// Gate node.
    pub node_gate: NodeRef,
    /// Source node.
    pub node_source: NodeRef,
    /// Name of the declared JFET model.
    pub model: String,
    /// Instance area: leading value or `area=`, else the model default (or
    /// 1).
    pub area: f64,
    /// Instance multiplier (`m=`); 1 unless given; reset to 1 (with a
    /// warning) when `<= 0`.
    pub m: f64,
    /// `off` flag (instance or model default).
    pub off: bool,
    /// `ic=` (instance or model default); ignored in plain `.op`.
    pub ic: Option<f64>,
    /// `ic-vds=` (instance or model default); ignored in plain `.op`.
    pub ic_vds: Option<f64>,
    /// `ic-vgs=` (instance or model default); ignored in plain `.op`.
    pub ic_vgs: Option<f64>,
    /// Instance temperature in °C (instance `temp=` or model default);
    /// `Some` selects the `temp` branch of the temperature resolution.
    pub temp: Option<f64>,
    /// Instance temperature delta in kelvin (plain ΔT, instance `dtemp=`
    /// or model default).
    pub dtemp: Option<f64>,
}

/// A voltage-controlled switch instance (fully validated).
#[derive(Debug, Clone, PartialEq)]
pub struct Switch {
    /// Device name as written (unique across the netlist).
    pub name: String,
    /// Switch positive node (S+).
    pub node_pos: NodeRef,
    /// Switch negative node (S−).
    pub node_neg: NodeRef,
    /// Control positive node; `v_ctrl = v(ctrl_pos) − v(ctrl_neg)`.
    pub node_ctrl_pos: NodeRef,
    /// Control negative node.
    pub node_ctrl_neg: NodeRef,
    /// Name of the declared switch model.
    pub model: String,
    /// `on`/`off` flags (last occurrence wins), else the model's
    /// `def_state`, else `None`.
    pub initial_state: Option<bool>,
}

/// A current-controlled voltage source (`H`, ccvs).
#[derive(Debug, Clone, PartialEq)]
pub struct Cvcs {
    /// Device name as written (unique across the netlist).
    pub name: String,
    /// Output positive terminal `n+`.
    pub node_pos: NodeRef,
    /// Output negative terminal `n−`.
    pub node_neg: NodeRef,
    /// Name of the controlling branch source (`cbr`).
    pub control: String,
    /// Index of the controlling device in `Circuit::devices` (resolved by
    /// the parser post-pass).
    pub control_idx: usize,
    /// Gain (V/A).
    pub gain: f64,
}

/// A voltage-controlled voltage source (`E`, vcvs).
#[derive(Debug, Clone, PartialEq)]
pub struct Vvcs {
    /// Device name as written (unique across the netlist).
    pub name: String,
    /// Output positive terminal `n+`.
    pub node_pos: NodeRef,
    /// Output negative terminal `n−`.
    pub node_neg: NodeRef,
    /// Control positive node.
    pub node_ctrl_pos: NodeRef,
    /// Control negative node.
    pub node_ctrl_neg: NodeRef,
    /// Gain (dimensionless).
    pub gain: f64,
}

/// A voltage-controlled current source (`G`, vccs).
#[derive(Debug, Clone, PartialEq)]
pub struct Vccs {
    /// Device name as written (unique across the netlist).
    pub name: String,
    /// Output positive terminal `n+`.
    pub node_pos: NodeRef,
    /// Output negative terminal `n−`.
    pub node_neg: NodeRef,
    /// Control positive node.
    pub node_ctrl_pos: NodeRef,
    /// Control negative node.
    pub node_ctrl_neg: NodeRef,
    /// Gain (siemens).
    pub gain: f64,
}

/// A current-controlled current source (`F`, cccs).
#[derive(Debug, Clone, PartialEq)]
pub struct Cccs {
    /// Device name as written (unique across the netlist).
    pub name: String,
    /// Output positive terminal `n+`.
    pub node_pos: NodeRef,
    /// Output negative terminal `n−`.
    pub node_neg: NodeRef,
    /// Name of the controlling branch source (`cbr`).
    pub control: String,
    /// Index of the controlling device in `Circuit::devices` (resolved by
    /// the parser post-pass).
    pub control_idx: usize,
    /// Gain (dimensionless).
    pub gain: f64,
}

/// A mutual inductance coupling (`K`). No nodes and no branch
/// current: in `.op` the coupled inductors are shorts and the mutual stamp
/// scales with `CKTag[0]` = 0 (C `indload.c`/`muttemp.c`), so the coupling
/// contributes nothing to the operating point (see
/// `netlist-subset.md`).
#[derive(Debug, Clone, PartialEq)]
pub struct Mutual {
    /// Device name as written (unique across the netlist).
    pub name: String,
    /// Names of the coupled `L` devices (2 or more, variable-length
    /// form), stored as-is — no pairwise expansion (validation-only in
    /// `.op`; expansion deferred with transient).
    pub inds: Vec<String>,
    /// Coupling coefficient, validated to −1..1 at parse time.
    pub k: f64,
}

/// A behavioral E/G source with a `VALUE={expr}` expression (LTspice
/// dialect; `.op` only — see `netlist-subset.md`).
#[derive(Debug, Clone, PartialEq)]
pub struct ExpressionSource {
    /// Device name as written (unique across the netlist).
    pub name: String,
    /// Output positive terminal `n+`.
    pub node_pos: NodeRef,
    /// Output negative terminal `n−`.
    pub node_neg: NodeRef,
    /// `true` for an `E` line (voltage source: adds a branch-current
    /// unknown), `false` for a `G` line (current source).
    pub is_v: bool,
    /// The parsed expression; parameter references are folded to constants
    /// at parse time (scope-resolved), so evaluation needs voltages only.
    pub expression: expression::Node,
    /// Netlist line of the source line; wraps runtime evaluation errors.
    pub line: u32,
}

/// One device of the netlist (fully validated).
#[derive(Debug, Clone, PartialEq)]
pub enum Device {
    /// A linear element.
    Lin(Element),
    /// A diode (nonlinear).
    Diode(Diode),
    /// A BJT (nonlinear).
    Bjt(Bjt),
    /// A JFET (nonlinear).
    Jfet(Jfet),
    /// A voltage-controlled switch (nonlinear).
    Switch(Switch),
    /// A current-controlled voltage source (linear).
    Cvcs(Cvcs),
    /// A voltage-controlled voltage source (linear).
    Vvcs(Vvcs),
    /// A voltage-controlled current source (linear).
    Vccs(Vccs),
    /// A current-controlled current source (linear).
    Cccs(Cccs),
    /// A behavioral E/G source with `VALUE={expr}` (nonlinear).
    Expression(ExpressionSource),
    /// A mutual inductance coupling (no stamp in `.op`).
    Mutual(Mutual),
}

impl Device {
    /// The device name as written.
    pub fn name(&self) -> &str {
        match self {
            Device::Lin(e) => &e.name,
            Device::Diode(d) => &d.name,
            Device::Bjt(b) => &b.name,
            Device::Jfet(j) => &j.name,
            Device::Switch(s) => &s.name,
            Device::Cvcs(d) => &d.name,
            Device::Vvcs(d) => &d.name,
            Device::Vccs(d) => &d.name,
            Device::Cccs(d) => &d.name,
            Device::Expression(d) => &d.name,
            Device::Mutual(m) => &m.name,
        }
    }

    /// The external terminals in canonical order (diode: pos, neg; BJT:
    /// base, col, emit, subst; JFET: drain, gate, source; switch: pos,
    /// neg, ctrl pos, ctrl neg;
    /// `E`/`G`: pos, neg, ctrl pos, ctrl neg; `H`/`F`: pos, neg — the
    /// control of an `H`/`F` is a source name, not a node; behavioral
    /// `E`/`G`: pos, neg only — nodes inside `V(...)` references are
    /// **not** terminals; `K`: none — its refs are device names).
    pub fn terminals(&self) -> Vec<NodeRef> {
        match self {
            Device::Lin(e) => vec![e.node_a.clone(), e.node_b.clone()],
            Device::Diode(d) => vec![d.node_pos.clone(), d.node_neg.clone()],
            Device::Bjt(b) => vec![
                b.node_base.clone(),
                b.node_col.clone(),
                b.node_emit.clone(),
                b.node_subst.clone(),
            ],
            Device::Jfet(j) => vec![
                j.node_drain.clone(),
                j.node_gate.clone(),
                j.node_source.clone(),
            ],
            Device::Switch(s) => vec![
                s.node_pos.clone(),
                s.node_neg.clone(),
                s.node_ctrl_pos.clone(),
                s.node_ctrl_neg.clone(),
            ],
            Device::Cvcs(d) => vec![d.node_pos.clone(), d.node_neg.clone()],
            Device::Vvcs(d) => vec![
                d.node_pos.clone(),
                d.node_neg.clone(),
                d.node_ctrl_pos.clone(),
                d.node_ctrl_neg.clone(),
            ],
            Device::Vccs(d) => vec![
                d.node_pos.clone(),
                d.node_neg.clone(),
                d.node_ctrl_pos.clone(),
                d.node_ctrl_neg.clone(),
            ],
            Device::Cccs(d) => vec![d.node_pos.clone(), d.node_neg.clone()],
            Device::Expression(d) => vec![d.node_pos.clone(), d.node_neg.clone()],
            Device::Mutual(_) => Vec::new(),
        }
    }

    /// Whether the device adds a branch-current unknown to the MNA system
    /// (inductors, independent voltage sources, and the `H`/`E` controlled
    /// voltage sources; a behavioral `E` line too, a `VALUE={expr}` `G`
    /// line not).
    pub fn has_branch(&self) -> bool {
        match self {
            Device::Lin(e) => matches!(e.kind, ElementKind::L | ElementKind::V),
            Device::Cvcs(_) | Device::Vvcs(_) => true,
            Device::Expression(d) => d.is_v,
            _ => false,
        }
    }
}

/// The definition of one `.model` statement.
///
/// `BjtModel` is wide (496 B) but a netlist declares few models, so the
/// variant is kept unboxed.
#[allow(clippy::large_enum_variant)] // a handful of models per netlist; no boxing
#[derive(Debug, Clone, PartialEq)]
pub enum ModelDef {
    /// Diode model (type `d`).
    Diode(DiodeModel),
    /// BJT model (type `npn`/`pnp`).
    Bjt(BjtModel),
    /// JFET model (type `njf`/`pjf`).
    Jfet(JfetModel),
    /// Voltage-controlled switch model (type `sw`).
    Switch(SwitchModel),
}

/// Diode model parameters, resolved against the ngspice defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct DiodeModel {
    /// Saturation current (alias `js`), default 1e-14.
    pub is: f64,
    /// Emission coefficient, default 1.
    pub n: f64,
    /// Grading coefficient (alias `m`), default 0.5.
    pub mj: f64,
    /// Junction potential (alias `pb`), default 1.
    pub vj: f64,
    /// Zero-bias capacitance (aliases `cj0`, `cj`), default 0.
    pub cjo: f64,
    /// Series resistance, default 0.
    pub rs: f64,
    /// Transit time, default 0 (no effect in `.op`).
    pub tt: f64,
    /// Activation energy (eV), default 1.11.
    pub eg: f64,
    /// Saturation-current temperature exponent, default 3.
    pub xti: f64,
    /// Nominal temperature in K (parsed in °C, +273.15), default 300.15
    /// (REFTEMP).
    pub tnom: f64,
    /// Breakdown emission coefficient (alias `nz`); default = model `n`
    /// (resolved at solve time).
    pub nbv: Option<f64>,
    /// Breakdown voltage (aliases `vb`, `vrb`, `var`); enables the
    /// breakdown branch when given.
    pub bv: Option<f64>,
    /// Breakdown current (alias `ib`), default 1e-3.
    pub ibv: f64,
    /// Forward knee current (alias `ik`); enables the knee correction.
    pub ikf: Option<f64>,
    /// Reverse knee current.
    pub ikr: Option<f64>,
    /// Model default area, default 1.
    pub area: f64,
    /// Sidewall perimeter, default 0 (no effect in `.op`).
    pub pj: f64,
    /// Forward-bias capacitance coefficient, default 0.5 (no effect in
    /// `.op`).
    pub fc: f64,
    /// Instance default for `ic=` (model-line rule 3).
    pub def_ic: Option<f64>,
    /// Instance default for `off` (model-line rule 3).
    pub def_off: bool,
}

impl DiodeModel {
    /// The ngspice default diode model parameters (see
    /// `netlist-subset.md`).
    pub(crate) fn defaults() -> Self {
        Self {
            is: 1e-14,
            n: 1.0,
            mj: 0.5,
            vj: 1.0,
            cjo: 0.0,
            rs: 0.0,
            tt: 0.0,
            eg: 1.11,
            xti: 3.0,
            tnom: 300.15, // REFTEMP (K)
            nbv: None,
            bv: None,
            ibv: 1e-3,
            ikf: None,
            ikr: None,
            area: 1.0,
            pj: 0.0,
            fc: 0.5,
            def_ic: None,
            def_off: false,
        }
    }
}

/// BJT model parameters, resolved against the ngspice defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct BjtModel {
    /// Device type: +1 (NPN) or −1 (PNP); the last `npn`/`pnp` token wins.
    pub type_: i32,
    /// Substrate type: +1 (VERTICAL) or −1 (LATERAL); the rounded `subs`
    /// when exactly ±1, else the type default.
    pub subs: i32,
    /// Nominal temperature in K (parsed in °C, +273.15), default =
    /// `.options tnom` (CKTnomTemp).
    pub tnom: f64,
    /// Saturation current, default 1e-16; `<= 0` → warning + reset.
    pub is: f64,
    /// Explicit BE saturation current.
    pub ibe: Option<f64>,
    /// Explicit BC saturation current.
    pub ibc: Option<f64>,
    /// Ideal forward beta, default 100.
    pub bf: f64,
    /// BE emission coefficient, default 1.
    pub nf: f64,
    /// Forward Early voltage (alias `va`); `given && != 0` →
    /// `invEarlyF = 1/vaf` at solve time.
    pub vaf: Option<f64>,
    /// Forward roll-off current (alias `ik`); `given && != 0` →
    /// `invRollOffF` at solve time.
    pub ikf: Option<f64>,
    /// BE leakage (alias `c2`), default 0; SPICE2 scaling at solve time.
    pub ise: Option<f64>,
    /// BE leakage emission coefficient, default 1.5.
    pub ne: f64,
    /// Ideal reverse beta, default 1.
    pub br: f64,
    /// BC emission coefficient, default 1.
    pub nr: f64,
    /// Reverse Early voltage (alias `vb`); `given && != 0` →
    /// `invEarlyR` at solve time.
    pub var: Option<f64>,
    /// Reverse roll-off current; `given && != 0` → `invRollOffR` at solve
    /// time.
    pub ikr: Option<f64>,
    /// BC leakage (alias `c4`), default 0; SPICE2 scaling at solve time.
    pub isc: Option<f64>,
    /// BC leakage emission coefficient, default 2.
    pub nc: f64,
    /// Base resistance, default 0.
    pub rb: f64,
    /// Emitter resistance, default 0.
    pub re: f64,
    /// Collector resistance, default 0.
    pub rc: f64,
    /// BE junction capacitance, default 0 (no effect in `.op`).
    pub cje: f64,
    /// BC junction capacitance, default 0 (no effect in `.op`).
    pub cjc: f64,
    /// Substrate junction capacitance (aliases `csub`, `ccs`), default 0.
    pub cjs: f64,
    /// Forward transit time, default 0 (no effect in `.op`).
    pub tf: f64,
    /// Reverse transit time, default 0 (no effect in `.op`).
    pub tr: f64,
    /// BE junction built-in potential (alias `pe`), default 0.75.
    pub vje: f64,
    /// BE junction grading coefficient (alias `me`), default 0.33.
    pub mje: f64,
    /// BC junction built-in potential (alias `pc`), default 0.75.
    pub vjc: f64,
    /// BC junction grading coefficient (alias `mc`), default 0.33.
    pub mjc: f64,
    /// BC capacitance coefficient, default 1.0.
    pub xcjc: f64,
    /// Substrate junction built-in potential (alias `ps`), default 0.75.
    pub vjs: f64,
    /// Substrate junction grading coefficient (alias `ms`), default 0.
    pub mjs: f64,
    /// Beta temperature exponent, default 0.
    pub xtb: f64,
    /// Energy gap (eV), default 1.11.
    pub eg: f64,
    /// Temperature exponent for IS, default 3.
    pub xti: f64,
    /// Forward-bias junction fit parameter, default 0 (no effect in `.op`).
    pub fc: f64,
    /// Substrate saturation current; `Some` when present on the line (even
    /// as `0`), which selects the substrate junction model at solve time.
    pub iss: Option<f64>,
    /// Substrate emission coefficient, default 1.0.
    pub ns: f64,
    /// Beta roll-off coefficient (alias `nk`); `Some` when given (clamped
    /// to 1.0 when > 1); `None` → the "nkf unset" solve branch.
    pub nkf: Option<f64>,
    /// Instance defaults from model-line rule 3 (first occurrence wins).
    pub def_area: Option<f64>,
    pub def_areab: Option<f64>,
    pub def_areac: Option<f64>,
    pub def_off: bool,
    pub def_ic: Option<f64>,
    pub def_icvbe: Option<f64>,
    pub def_icvce: Option<f64>,
}

impl BjtModel {
    /// The ngspice default BJT model parameters (see
    /// `netlist-subset.md`). `type_` is the
    /// device type (+1 npn / −1 pnp); `subs` starts as the type default and
    /// is resolved against a `subs` token at parse time. `tnom` is
    /// `.options tnom` as stored (CKTnomTemp, already K when given).
    pub(crate) fn defaults(type_: i32, tnom: f64) -> Self {
        Self {
            type_,
            subs: type_,
            tnom,
            is: 1e-16,
            ibe: None,
            ibc: None,
            bf: 100.0,
            nf: 1.0,
            vaf: None,
            ikf: None,
            ise: None,
            ne: 1.5,
            br: 1.0,
            nr: 1.0,
            var: None,
            ikr: None,
            isc: None,
            nc: 2.0,
            rb: 0.0,
            re: 0.0,
            rc: 0.0,
            cje: 0.0,
            cjc: 0.0,
            cjs: 0.0,
            tf: 0.0,
            tr: 0.0,
            vje: 0.75,
            mje: 0.33,
            vjc: 0.75,
            mjc: 0.33,
            xcjc: 1.0,
            vjs: 0.75,
            mjs: 0.0,
            xtb: 0.0,
            eg: 1.11,
            xti: 3.0,
            fc: 0.0,
            iss: None,
            ns: 1.0,
            nkf: None,
            def_area: None,
            def_areab: None,
            def_areac: None,
            def_off: false,
            def_ic: None,
            def_icvbe: None,
            def_icvce: None,
        }
    }
}

/// JFET model parameters, resolved against the ngspice defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct JfetModel {
    /// Device type: +1 (NJF) or −1 (PJF); the last `njf`/`pjf` token wins.
    pub type_: i32,
    /// Pinch-off voltage, default −2.
    pub vt0: f64,
    /// Transconductance parameter, default 1e-4.
    pub beta: f64,
    /// Channel-length modulation, default 0.
    pub lambda: f64,
    /// Drain ohmic resistance (Ω), default 0 (no prime node).
    pub rd: f64,
    /// Source ohmic resistance (Ω), default 0 (no prime node).
    pub rs: f64,
    /// Bulk potential (used by `Bfac`), default 1.
    pub pb: f64,
    /// Saturation current of the gate diodes, default 1e-14.
    pub is: f64,
    /// Gate-diode emission coefficient, default 1.
    pub n: f64,
    /// Depletion-capacitance coefficient, default 0.5 (clamped ≤ 0.95 at
    /// solve time); inert in `.op` apart from the clamp warning.
    pub fc: f64,
    /// Equation parameter (Sydney form), default 1.
    pub b: f64,
    /// Nominal temperature in K (parsed in °C, +273.15), default =
    /// `.options tnom` (CKTnomTemp).
    pub tnom: f64,
    /// Threshold voltage tempco (V/K), default 0.
    pub tcv: f64,
    /// Absolute threshold tempco (V/K); `Some` replaces `tcv` at solve time.
    pub vtotc: Option<f64>,
    /// Beta temperature exponent, default 0.
    pub bex: f64,
    /// Beta temperature coefficient; `Some` replaces `bex` at solve time.
    pub betatce: Option<f64>,
    /// Saturation-current temperature exponent; applied only when `Some`
    /// (the C default 3 is not applied — C behavior).
    pub xti: Option<f64>,
    /// Bandgap (eV), default 1.11.
    pub eg: f64,
    /// Flicker noise index, default 0 (inert in `.op`).
    pub kf: f64,
    /// Flicker noise area, default 1 (inert in `.op`).
    pub af: f64,
    /// Noise level, default 2 (inert in `.op`).
    pub nlev: f64,
    /// Gate-drain noise, default 1 (inert in `.op`).
    pub gdsnoi: f64,
    /// Zero-order gate-source capacitance, default 0 (inert in `.op`).
    pub cgs: f64,
    /// Zero-order gate-drain capacitance, default 0 (inert in `.op`).
    pub cgd: f64,
    /// Instance defaults from model-line rule 3 (first occurrence wins).
    pub def_area: Option<f64>,
    pub def_off: bool,
    pub def_ic: Option<f64>,
    pub def_ic_vds: Option<f64>,
    pub def_ic_vgs: Option<f64>,
    pub def_temp: Option<f64>,
    pub def_dtemp: Option<f64>,
}

impl JfetModel {
    /// The ngspice default JFET model parameters (see
    /// `netlist-subset.md`).
    /// `type_` is the device type (+1 njf / −1 pjf); `tnom` is
    /// `.options tnom` as stored (CKTnomTemp, already K when given).
    pub(crate) fn defaults(type_: i32, tnom: f64) -> Self {
        Self {
            type_,
            vt0: -2.0,
            beta: 1e-4,
            lambda: 0.0,
            rd: 0.0,
            rs: 0.0,
            pb: 1.0,
            is: 1e-14,
            n: 1.0,
            fc: 0.5,
            b: 1.0,
            tnom,
            tcv: 0.0,
            vtotc: None,
            bex: 0.0,
            betatce: None,
            xti: None,
            eg: 1.11,
            kf: 0.0,
            af: 1.0,
            nlev: 2.0,
            gdsnoi: 1.0,
            cgs: 0.0,
            cgd: 0.0,
            def_area: None,
            def_off: false,
            def_ic: None,
            def_ic_vds: None,
            def_ic_vgs: None,
            def_temp: None,
            def_dtemp: None,
        }
    }
}

/// Switch model parameters, resolved against the ngspice defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct SwitchModel {
    /// Threshold voltage, default 0.
    pub vt: f64,
    /// Hysteresis voltage, default 0.
    pub vh: f64,
    /// On-resistance (raw ohms); `gon = 1/ron` else 1.0 S at solve time.
    pub ron: Option<f64>,
    /// Off-resistance (raw ohms); `goff = 1/roff` else CKTgmin at solve
    /// time.
    pub roff: Option<f64>,
    /// Instance default for `on`/`off` (model-line rule 3, first
    /// occurrence wins).
    pub def_state: Option<bool>,
}

impl SwitchModel {
    /// The ngspice default switch model parameters (see
    /// `netlist-subset.md`).
    pub(crate) fn defaults() -> Self {
        Self {
            vt: 0.0,
            vh: 0.0,
            ron: None,
            roff: None,
            def_state: None,
        }
    }
}

/// One declared `.model` statement.
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    /// Model name as written (unique across the netlist).
    pub name: String,
    /// The resolved definition.
    pub def: ModelDef,
}

/// One expanded `X` instance (see `netlist-subset.md`):
/// recorded during subcircuit expansion for the `.op` pin-current report.
#[derive(Debug, Clone, PartialEq)]
pub struct Instance {
    /// The instance chain: the refdes as written (case preserved), with
    /// `.` between the refdes of nested instances (e.g. `x1`, `x9.x1`).
    pub chain: String,
    /// The pins in `.SUBCKT` port order, as `(formal port, actual net)`
    /// pairs; the actual is the net token as written on the `X` line
    /// (nested instances: after the enclosing renaming).
    pub pins: Vec<(String, String)>,
}

/// A fully parsed and validated netlist.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Circuit {
    /// The `.title` text, if present.
    pub title: Option<String>,
    /// Devices in netlist order.
    pub devices: Vec<Device>,
    /// Declared models in order of appearance.
    pub models: Vec<Model>,
    /// `.options`, merged over the defaults.
    pub options: Options,
    /// Warnings (empty in the linear path; nonlinear: diode `m <= 0`,
    /// BJT `is <= 0`).
    pub warnings: Vec<String>,
    /// Whether `.op` was declared.
    pub has_op: bool,
    /// The 1-based line number of `.op`, when present.
    pub op_line: Option<u32>,
    /// The expanded `X` instances in expansion order (a nested instance
    /// follows its parent); used for the pin currents.
    pub instances: Vec<Instance>,
    /// The `.tran` analysis, if declared (`.op` and `.tran` are mutually
    /// exclusive); `None` for an `.op`-only deck.
    pub tran: Option<TranSpec>,
    /// The `.ic` initial-condition pairs `V(<node>) = <value>`, in deck
    /// order; unknown-node pairs are dropped (with a warning) in the
    /// post-parse pass. Empty when no `.ic` line is present.
    pub ics: Vec<(String, f64)>,
}

/// The `.tran` transient-analysis specification (docs "S3 — grammar and
/// validation"): `.tran Tstep Tstop [Tstart [Tmax]] [uic]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TranSpec {
    /// `Tstep` — the printed/output time step; also the C default for some
    /// source-function parameters. Always > 0: a deck `Tstep` of 0 is
    /// substituted with `Tstop/1000` (divergence D10); negative values are
    /// rejected at parse.
    pub tstep: f64,
    /// `Tstop` — the final simulation time. Always > 0 (validated).
    pub tstop: f64,
    /// `Tstart` — gates output only (points with `time < tstart` are
    /// computed but not emitted); the simulation always starts at 0.
    /// Defaults to 0.
    pub tstart: f64,
    /// `Tmax` — the maximum step; `<= 0` (the default) derives it from
    /// `tstep`/`tstop` in the driver. Any value is accepted (no validation).
    pub tmax: f64,
    /// `uic` — use initial conditions: skip the t = 0 op dump and seed the
    /// reactive devices from `.ic`/0 (docs "S3 — first-step history").
    pub uic: bool,
    /// The 1-based line number of the `.tran` statement.
    pub line: u32,
}

/// A transient source function (`PULSE`/`SINE`/`EXP`/`PWL`/`SFFM`/`AM`)
/// with its raw parsed arguments, evaluated at the current simulation time
/// in `.tran` with the C simulation-constant defaults (docs "S3 — source
/// functions in `.tran`"; C `vsrcload.c`). The standalone `.op` analysis
/// keeps the separate t = 0, 0-default evaluation (`parser::sources`).
#[derive(Debug, Clone, PartialEq)]
pub struct SourceFunc {
    /// The function name, upper-cased for matching (`vsrcload.c` cases).
    func: String,
    /// The raw arguments in order (`.param`/unit-substituted at parse).
    args: Vec<f64>,
}

impl SourceFunc {
    /// Build a `SourceFunc` from the upper-cased name and raw arguments.
    pub(crate) fn new(func: String, args: Vec<f64>) -> Self {
        Self { func, args }
    }

    /// True for a `PWL` function whose time points are non-increasing: the
    /// time points are the even-indexed arguments and a time point `<=` the
    /// previous one is the condition (C `vsrcpar.c:116-122`,
    /// `isrcpar.c:116-122`). Any other function is never non-increasing.
    pub(crate) fn pwl_nonincreasing(&self) -> bool {
        if self.func != "PWL" {
            return false;
        }
        // C loops `i < order/2 - 1` comparing `coeffs[2*(i+1)] <= coeffs[2*i]`;
        // `order >= 2` for PWL, so `order/2 >= 1` and the range is sound.
        let pairs = self.args.len() / 2;
        (1..pairs).any(|i| self.args[2 * i] <= self.args[2 * (i - 1)])
    }

    /// Evaluate at simulation time `t` (`time` in `vsrcload.c`), with
    /// `tstep`/`tstop` the `.tran` Tstep/Tstop (the C `CKTstep`/
    /// `CKTfinalTime` defaults). `name` is the device name (the MDI-clamp
    /// warnings); any warning is pushed to `warnings`. Every formula is
    /// C-verified (`vsrcload.c:97-378`); the per-function defaults are the
    /// simulation constants, not the 0-defaults of the `.op` t = 0 path.
    pub(crate) fn eval(
        &self,
        t: f64,
        tstep: f64,
        tstop: f64,
        name: &str,
        warnings: &mut Vec<String>,
    ) -> f64 {
        let a = |i: usize| self.args.get(i).copied().unwrap_or(0.0);
        let order = self.args.len();
        let pi = std::f64::consts::PI;
        match self.func.as_str() {
            // vsrcload.c:97-178. The 8th argument is the pulse count N
            // (non-xs build): N > 0 -> tmax = N*Per, and a time past tmax
            // holds V1.
            "PULSE" => {
                let (v1, v2) = (a(0), a(1));
                let td = if order > 2 { a(2) } else { 0.0 };
                let tr = if order > 3 && a(3) > 0.0 { a(3) } else { tstep };
                let tf = if order > 4 && a(4) > 0.0 { a(4) } else { tstep };
                let pw = if order == 5 {
                    0.0
                } else if order > 5 && a(5) >= 0.0 {
                    a(5)
                } else {
                    tstop
                };
                let per = if order > 6 && a(6) > 0.0 { a(6) } else { tstop };
                let mut time = t - td;
                let mut tmax = 1e99;
                let n = if order > 7 { a(7) } else { 0.0 };
                if n > 0.0 {
                    tmax = n * per;
                }
                if time > tmax {
                    v1
                } else {
                    if time > per {
                        time -= per * (time / per).floor();
                    }
                    if time <= 0.0 || time >= tr + pw + tf {
                        v1
                    } else if time >= tr && time <= tr + pw {
                        v2
                    } else if time < tr {
                        v1 + (v2 - v1) * time / tr
                    } else {
                        v2 + (v1 - v2) * (time - (tr + pw)) / tf
                    }
                }
            }
            // vsrcload.c:180-210. F missing or 0 -> 1/tstop.
            "SIN" | "SINE" => {
                let phase = (if order > 5 { a(5) } else { 0.0 }).to_radians();
                let (vo, va) = (a(0), a(1));
                let freq = if order > 2 && a(2) != 0.0 {
                    a(2)
                } else {
                    1.0 / tstop
                };
                let td = if order > 3 { a(3) } else { 0.0 };
                let theta = if order > 4 { a(4) } else { 0.0 };
                let time = t - td;
                if time <= 0.0 {
                    vo + va * phase.sin()
                } else {
                    vo + va * (freq * time * 2.0 * pi + phase).sin() * (-time * theta).exp()
                }
            }
            // vsrcload.c:212-239. Td1/Tau1 missing or 0 -> tstep; Td2 ->
            // Td1 + tstep; Tau2 -> tstep.
            "EXP" => {
                let (v1, v2) = (a(0), a(1));
                let td1 = if order > 2 && a(2) != 0.0 {
                    a(2)
                } else {
                    tstep
                };
                let tau1 = if order > 3 && a(3) != 0.0 {
                    a(3)
                } else {
                    tstep
                };
                let td2 = if order > 4 && a(4) != 0.0 {
                    a(4)
                } else {
                    td1 + tstep
                };
                let tau2 = if order > 5 && a(5) != 0.0 {
                    a(5)
                } else {
                    tstep
                };
                if t <= td1 {
                    v1
                } else if t <= td2 {
                    v1 + (v2 - v1) * (1.0 - (-((t - td1) / tau1)).exp())
                } else {
                    v1 + (v2 - v1) * (1.0 - (-((t - td1) / tau1)).exp())
                        + (v1 - v2) * (1.0 - (-((t - td2) / tau2)).exp())
                }
            }
            // vsrcload.c:241-295. Fc has no zero-check; Mdi defaults to 90;
            // Fm missing/0 -> 500/tstop. The Mdi clamp warns per occurrence
            // (docs divergence D4).
            "SFFM" => {
                let (vo, va) = (a(0), a(1));
                let fc = if order > 2 { a(2) } else { 5.0 / tstop };
                let mut mdi = if order > 3 { a(3) } else { 90.0 };
                let fm = if order > 4 && a(4) != 0.0 {
                    a(4)
                } else {
                    500.0 / tstop
                };
                let td = if order > 5 { a(5) } else { 0.0 };
                let phasem = (if order > 6 { a(6) } else { 0.0 }).to_radians();
                let phasec = (if order > 7 { a(7) } else { 0.0 }).to_radians();
                if mdi > fc / fm {
                    mdi = fc / fm;
                    warnings.push(format!("MDI in '{name}' limited to FC/FM"));
                } else if mdi < 0.0 {
                    mdi = 0.0;
                    warnings.push(format!("MDI in '{name}' set to 0"));
                }
                let time = t - td;
                if time <= 0.0 {
                    0.0
                } else {
                    vo + va
                        * ((2.0 * pi * fc * time + phasec) + mdi * (2.0 * pi * fm * time + phasem))
                            .sin()
                }
            }
            // vsrcload.c:296-329. Vma defaults to 1; Fm -> 5/tstop; Fc ->
            // 500/tstop (neither zero-checked).
            "AM" => {
                let (vo, vmo) = (a(0), a(1));
                let vma = if order > 2 { a(2) } else { 1.0 };
                let fm = if order > 3 { a(3) } else { 5.0 / tstop };
                let fc = if order > 4 { a(4) } else { 500.0 / tstop };
                let td = if order > 5 { a(5) } else { 0.0 };
                let phasem = (if order > 6 { a(6) } else { 0.0 }).to_radians();
                let phasec = (if order > 7 { a(7) } else { 0.0 }).to_radians();
                let time = t - td;
                if time <= 0.0 {
                    0.0
                } else {
                    vo + (vmo + vma * (2.0 * pi * fm * time + phasem).sin())
                        * (2.0 * pi * fc * time + phasec).sin()
                }
            }
            // vsrcload.c:331-378. No repeat support (docs divergence D2):
            // past the last breakpoint the value is the last breakpoint
            // value. `rdelay` is unsupported, so the time is not shifted.
            "PWL" => {
                if t <= a(0) {
                    return a(1);
                }
                let end_time = a(order - 2);
                if t > end_time {
                    return a(order - 1);
                }
                let mut i = 2;
                while i < order {
                    if a(i) >= t {
                        let mut tt = t - a(i - 2);
                        tt /= a(i) - a(i - 2);
                        return a(i - 1) + tt * (a(i + 1) - a(i - 1));
                    }
                    i += 2;
                }
                a(order - 1)
            }
            // Unreachable: the name is validated at parse time.
            _ => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SourceFunc;

    fn sf(func: &str, args: &[f64]) -> SourceFunc {
        SourceFunc::new(func.to_string(), args.to_vec())
    }

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    // tstep/tstop are the `.tran` Tstep/Tstop; the formulas only use them
    // for the per-function defaults exercised below.
    const TSTEP: f64 = 1e-6;
    const TSTOP: f64 = 10e-6;

    #[test]
    fn source_pulse_levels_and_train() {
        // PULSE(V1 V2 Td Tr Tf Pw Per): 0->5, Tr=Tf=1, Pw=3, Per=10.
        let p = sf("PULSE", &[0.0, 5.0, 0.0, 1.0, 1.0, 3.0, 10.0]);
        let mut w = Vec::new();
        assert!(approx(p.eval(0.0, TSTEP, TSTOP, "V1", &mut w), 0.0)); // t'<=0 -> V1
        assert!(approx(p.eval(0.5, TSTEP, TSTOP, "V1", &mut w), 2.5)); // rise 0< t' <Tr
        assert!(approx(p.eval(2.0, TSTEP, TSTOP, "V1", &mut w), 5.0)); // Tr<=t'<=Tr+Pw -> V2
        assert!(approx(p.eval(5.0, TSTEP, TSTOP, "V1", &mut w), 0.0)); // t'>=Tr+Pw+Tf -> V1
        assert!(w.is_empty());

        // 8th arg N=3, Per=2 -> tmax = 6; past tmax holds V1.
        let n = sf("PULSE", &[0.0, 5.0, 0.0, 1.0, 1.0, 1.0, 2.0, 3.0]);
        assert!(approx(n.eval(1.5, TSTEP, TSTOP, "V1", &mut w), 5.0)); // first pulse high
        assert!(approx(n.eval(7.0, TSTEP, TSTOP, "V1", &mut w), 0.0)); // t > tmax -> V1
    }

    #[test]
    fn source_sine_quarter_period() {
        // SINE(Vo Va F): 1 Hz, at t = 0.25 the phase is pi/2 -> Va.
        let s = sf("SINE", &[0.0, 5.0, 1.0]);
        let mut w = Vec::new();
        assert!(approx(s.eval(0.0, TSTEP, TSTOP, "V1", &mut w), 0.0)); // t'<=0 branch
        assert!(approx(s.eval(0.25, TSTEP, TSTOP, "V1", &mut w), 5.0));
    }

    #[test]
    fn source_exp_rise() {
        // EXP(V1 V2 Td1 Tau1 Td2 Tau2): rise from 0 toward 5 after Td1=1.
        let e = sf("EXP", &[0.0, 5.0, 1.0, 1.0, 10.0, 1.0]);
        let mut w = Vec::new();
        assert!(approx(e.eval(0.5, TSTEP, TSTOP, "V1", &mut w), 0.0)); // t<=Td1 -> V1
                                                                       // t=2: V1 + (V2-V1)*(1 - exp(-(2-1)/1)) = 5*(1 - e^-1).
        let expect = 5.0 * (1.0 - (-1.0f64).exp());
        assert!(approx(e.eval(2.0, TSTEP, TSTOP, "V1", &mut w), expect));
    }

    #[test]
    fn source_pwl_interpolation() {
        // PWL(0 0 2 4): linear 0->4 over [0, 2].
        let p = sf("PWL", &[0.0, 0.0, 2.0, 4.0]);
        let mut w = Vec::new();
        assert!(approx(p.eval(-1.0, TSTEP, TSTOP, "V1", &mut w), 0.0)); // t<=t1 -> v1
        assert!(approx(p.eval(1.0, TSTEP, TSTOP, "V1", &mut w), 2.0)); // midpoint
        assert!(approx(p.eval(3.0, TSTEP, TSTOP, "V1", &mut w), 4.0)); // past end -> last
    }

    #[test]
    fn source_sffm_mdi_clamp_warnings() {
        let mut w = Vec::new();
        // Mdi(5) > Fc/Fm(1/1) -> clamp, warn.
        let s = sf("SFFM", &[0.0, 1.0, 1.0, 5.0, 1.0]);
        assert!(approx(s.eval(0.0, TSTEP, TSTOP, "VS1", &mut w), 0.0));
        assert_eq!(w, vec!["MDI in 'VS1' limited to FC/FM".to_string()]);

        // Mdi < 0 -> 0, warn.
        let mut w = Vec::new();
        let s = sf("SFFM", &[0.0, 1.0, 10.0, -5.0, 100.0]);
        assert!(approx(s.eval(0.0, TSTEP, TSTOP, "VS1", &mut w), 0.0));
        assert_eq!(w, vec!["MDI in 'VS1' set to 0".to_string()]);
    }

    #[test]
    fn source_am_quarter_period() {
        // AM(Vo Vmo Vma Fm Fc): 100 Hz; at t = 0.0025 (quarter period) both
        // sines are 1 -> (Vmo + Vma) * 1 = 2.
        let a = sf("AM", &[0.0, 1.0, 1.0, 100.0, 100.0]);
        let mut w = Vec::new();
        assert!(approx(a.eval(0.0, TSTEP, TSTOP, "V1", &mut w), 0.0)); // t'<=0 branch
        assert!(approx(a.eval(0.0025, TSTEP, TSTOP, "V1", &mut w), 2.0));
    }

    #[test]
    fn pwl_nonincreasing_detection() {
        assert!(!sf("PWL", &[0.0, 0.0, 1.0, 1.0, 2.0, 2.0]).pwl_nonincreasing());
        assert!(sf("PWL", &[0.0, 0.0, 2.0, 1.0, 1.0, 2.0]).pwl_nonincreasing());
        // Equal time points count as non-increasing (`<=`).
        assert!(sf("PWL", &[0.0, 0.0, 1.0, 1.0, 1.0, 2.0]).pwl_nonincreasing());
        // A single point cannot be non-increasing.
        assert!(!sf("PWL", &[0.0, 0.0]).pwl_nonincreasing());
        // Non-PWL functions are never non-increasing.
        assert!(!sf("PULSE", &[0.0, 5.0]).pwl_nonincreasing());
    }
}
