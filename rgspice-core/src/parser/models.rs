use crate::error::{Error, Result};
use crate::netlist::{BjtModel, DiodeModel, JfetModel, ModelDef, SwitchModel};
use crate::options::Options;

use super::{flag_value, rejoin, split_token, LineKind, ParamContext, Tokens};

/// Degrees Celsius to kelvin (CtoK).
const C_TO_K: f64 = 273.15;

/// A model name matches `[A-Za-z0-9_.]+`; from T1b, an expanded body model
/// also carries the instance-chain prefix separated by `:`
/// (`modtranslate`, `subckt.c:1786`).
pub(crate) fn is_valid_model_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == ':')
}

/// The level from a parsed value: `(int)(v + 0.5)` (truncation), with
/// out-of-range values (`< 0` or `> 99`) mapped to 1 silently.
pub(crate) fn level_from_value(v: f64) -> i32 {
    let lv = (v + 0.5) as i32;
    if !(0..=99).contains(&lv) {
        1
    } else {
        lv
    }
}

/// Model-line rules 4 and 5 (the full token as written is quoted).
fn model_rule45(token: &str, bare: &str, rule4: &[&str], line: u32) -> Error {
    if rule4.contains(&bare) {
        Error::at(
            format!("parameter '{token}' not supported in stage S2"),
            line,
        )
    } else {
        Error::at(format!("unrecognized parameter '{token}'"), line)
    }
}

/// Store the value only for the first occurrence (later ones are ignored
/// after their value was parsed and consumed).
fn set_first(target: &mut Option<f64>, value: f64) {
    if target.is_none() {
        *target = Some(value);
    }
}

/// Store the state only for the first occurrence.
fn set_first_bool(target: &mut Option<bool>, value: bool) {
    if target.is_none() {
        *target = Some(value);
    }
}

/// Parse one `.model` line: the type token dispatches, the parameter loop
/// resolves against the S2 defaults (parameter classification, docs
/// "S2 — model statements").
pub(crate) fn parse_model(
    name: &str,
    rest: &[String],
    line: u32,
    opts: &Options,
    param_ctx: &ParamContext,
    warnings: &mut Vec<String>,
) -> Result<ModelDef> {
    let Some(typ_tok) = rest.first() else {
        return Err(Error::at(format!("not a valid model line: '{name}'"), line));
    };
    // The type token matches case-insensitively (R7, divergence from the C
    // `strcmp`); sub-parsers and error messages get the token as written.
    match typ_tok.to_ascii_lowercase().as_str() {
        "d" => parse_model_diode(name, typ_tok.as_str(), &rest[1..], line, param_ctx),
        "npn" | "pnp" => parse_model_bjt(
            typ_tok.as_str(),
            name,
            &rest[1..],
            line,
            opts,
            param_ctx,
            warnings,
        ),
        "njf" | "pjf" => {
            parse_model_jfet(typ_tok.as_str(), name, &rest[1..], line, opts, param_ctx)
        }
        "sw" => parse_model_switch(name, typ_tok.as_str(), &rest[1..], line, param_ctx),
        _ => Err(Error::at(format!("unknown model type '{typ_tok}'"), line)),
    }
}

/// Parse one diode model line (type `d`).
fn parse_model_diode(
    name: &str,
    type_tok: &str,
    params: &[String],
    line: u32,
    param_ctx: &ParamContext,
) -> Result<ModelDef> {
    let line_str = rejoin(&format!("{name} {type_tok}"), params);
    let mut d = DiodeModel::s2_defaults();
    let mut level: Option<i32> = None;
    let mut tokens = Tokens::new(params, line, &line_str, LineKind::Model, param_ctx);
    while let Some(token) = tokens.peek() {
        let (bare, inline) = split_token(token);
        tokens.advance();
        // Parameter names match case-insensitively (R7); rule 4/5 errors
        // still quote the token as written (`model_rule45` takes `token`).
        let bare_lc = bare.to_ascii_lowercase();
        match bare_lc.as_str() {
            "d" => flag_value(inline, param_ctx, line)?,
            "is" | "js" => d.is = tokens.real(inline)?,
            "n" => d.n = tokens.real(inline)?,
            "mj" | "m" => d.mj = tokens.real(inline)?,
            "vj" | "pb" => d.vj = tokens.real(inline)?,
            "cjo" | "cj0" | "cj" => d.cjo = tokens.real(inline)?,
            "rs" => d.rs = tokens.real(inline)?,
            "tt" => d.tt = tokens.real(inline)?,
            "eg" => d.eg = tokens.real(inline)?,
            "xti" => d.xti = tokens.real(inline)?,
            "tnom" | "tref" => d.tnom = tokens.real(inline)? + C_TO_K,
            "nbv" | "nz" => d.nbv = Some(tokens.real(inline)?),
            "bv" | "vb" | "vrb" | "var" => d.bv = Some(tokens.real(inline)?),
            "ibv" | "ib" => d.ibv = tokens.real(inline)?,
            "ikf" | "ik" => d.ikf = Some(tokens.real(inline)?),
            "ikr" => d.ikr = Some(tokens.real(inline)?),
            "area" => d.area = tokens.real(inline)?,
            "pj" => d.pj = tokens.real(inline)?,
            "fc" => d.fc = tokens.real(inline)?,
            "level" => {
                let v = tokens.real(inline)?;
                if level.is_none() {
                    level = Some(level_from_value(v));
                }
            }
            "ic" => set_first(&mut d.def_ic, tokens.real(inline)?),
            "off" => {
                flag_value(inline, param_ctx, line)?;
                d.def_off = true;
            }
            _ => return Err(model_rule45(token, &bare_lc, DIODE_MODEL_RULE4, line)),
        }
    }
    // C warns on stderr and disables the knee correction; rgspice: hard
    // error (docs "S2 — errors"). Strict `<`: `1e-28` itself is accepted.
    if let Some(v) = d.ikf {
        if v < 1e-28 {
            return Err(Error::at(format!("ikf too small in model '{name}'"), line));
        }
    }
    if let Some(v) = d.ikr {
        if v < 1e-28 {
            return Err(Error::at(format!("ikr too small in model '{name}'"), line));
        }
    }
    match level {
        Some(lv) if lv != 1 => Err(Error::at(
            format!("diode model level {lv} not supported in stage S2"),
            line,
        )),
        _ => Ok(ModelDef::Diode(d)),
    }
}

/// Parse one BJT model line (type `npn`/`pnp`).
fn parse_model_bjt(
    type_tok: &str,
    name: &str,
    params: &[String],
    line: u32,
    opts: &Options,
    param_ctx: &ParamContext,
    warnings: &mut Vec<String>,
) -> Result<ModelDef> {
    let line_str = rejoin(&format!("{name} {type_tok}"), params);
    let mut type_ = if type_tok.eq_ignore_ascii_case("pnp") {
        -1
    } else {
        1
    };
    let mut m = BjtModel::s2_defaults(type_, opts.tnom);
    let mut level: Option<i32> = None;
    let mut subs_raw: Option<i32> = None;
    let mut tokens = Tokens::new(params, line, &line_str, LineKind::Model, param_ctx);
    while let Some(token) = tokens.peek() {
        let (bare, inline) = split_token(token);
        tokens.advance();
        // Parameter names match case-insensitively (R7); errors quote `token`.
        let bare_lc = bare.to_ascii_lowercase();
        match bare_lc.as_str() {
            "npn" => {
                flag_value(inline, param_ctx, line)?;
                type_ = 1;
            }
            "pnp" => {
                flag_value(inline, param_ctx, line)?;
                type_ = -1;
            }
            "subs" => subs_raw = Some(tokens.int(inline)?),
            "tnom" | "tref" => m.tnom = tokens.real(inline)? + C_TO_K,
            "is" => m.is = tokens.real(inline)?,
            "ibe" => m.ibe = Some(tokens.real(inline)?),
            "ibc" => m.ibc = Some(tokens.real(inline)?),
            "bf" => m.bf = tokens.real(inline)?,
            "nf" => m.nf = tokens.real(inline)?,
            "vaf" | "va" => m.vaf = Some(tokens.real(inline)?),
            "ikf" | "ik" => m.ikf = Some(tokens.real(inline)?),
            "ise" | "c2" => m.ise = Some(tokens.real(inline)?),
            "ne" => m.ne = tokens.real(inline)?,
            "br" => m.br = tokens.real(inline)?,
            "nr" => m.nr = tokens.real(inline)?,
            "var" | "vb" => m.var = Some(tokens.real(inline)?),
            "ikr" => m.ikr = Some(tokens.real(inline)?),
            "isc" | "c4" => m.isc = Some(tokens.real(inline)?),
            "nc" => m.nc = tokens.real(inline)?,
            "rb" => m.rb = tokens.real(inline)?,
            "re" => m.re = tokens.real(inline)?,
            "rc" => m.rc = tokens.real(inline)?,
            "cje" => m.cje = tokens.real(inline)?,
            "vje" | "pe" => m.vje = tokens.real(inline)?,
            "mje" | "me" => m.mje = tokens.real(inline)?,
            "tf" => m.tf = tokens.real(inline)?,
            "tr" => m.tr = tokens.real(inline)?,
            "cjc" => m.cjc = tokens.real(inline)?,
            "vjc" | "pc" => m.vjc = tokens.real(inline)?,
            "mjc" | "mc" => m.mjc = tokens.real(inline)?,
            "xcjc" => m.xcjc = tokens.real(inline)?,
            "cjs" | "csub" | "ccs" => m.cjs = tokens.real(inline)?,
            "vjs" | "ps" => m.vjs = tokens.real(inline)?,
            "mjs" | "ms" => m.mjs = tokens.real(inline)?,
            "xtb" => m.xtb = tokens.real(inline)?,
            "eg" => m.eg = tokens.real(inline)?,
            "xti" => m.xti = tokens.real(inline)?,
            "fc" => m.fc = tokens.real(inline)?,
            "iss" => m.iss = Some(tokens.real(inline)?),
            "ns" => m.ns = tokens.real(inline)?,
            "nkf" | "nk" => {
                let v = tokens.real(inline)?;
                m.nkf = Some(if v > 1.0 { 1.0 } else { v });
            }
            "tlev" | "tlevc" => {
                let v = tokens.int(inline)?;
                if v != 0 {
                    return Err(Error::at(
                        format!("parameter '{token}' must be 0 in stage S2"),
                        line,
                    ));
                }
            }
            "level" => {
                let v = tokens.real(inline)?;
                if level.is_none() {
                    level = Some(level_from_value(v));
                }
            }
            "m" => {
                tokens.real(inline)?;
            }
            "area" => set_first(&mut m.def_area, tokens.real(inline)?),
            "areab" => set_first(&mut m.def_areab, tokens.real(inline)?),
            "areac" => set_first(&mut m.def_areac, tokens.real(inline)?),
            "off" => {
                flag_value(inline, param_ctx, line)?;
                m.def_off = true;
            }
            "ic" => set_first(&mut m.def_ic, tokens.real(inline)?),
            "icvbe" => set_first(&mut m.def_icvbe, tokens.real(inline)?),
            "icvce" => set_first(&mut m.def_icvce, tokens.real(inline)?),
            _ => return Err(model_rule45(token, &bare_lc, BJT_MODEL_RULE4, line)),
        }
    }

    // Post-loop: final type (last flag wins), subs (the final device type
    // decides the fallback), level dispatch, then the `is <= 0` warning.
    m.type_ = type_;
    m.subs = match subs_raw {
        Some(1) => 1,
        Some(-1) => -1,
        _ => type_,
    };
    match level {
        None | Some(0) | Some(1) | Some(2) => {}
        Some(lv) if lv == 4 || lv == 9 => {
            return Err(Error::at(
                format!("model level {lv} (VBIC) not supported in stage S2"),
                line,
            ));
        }
        Some(lv) => {
            return Err(Error::at(
                format!("model level {lv} not supported in stage S2"),
                line,
            ));
        }
    }
    if m.is <= 0.0 {
        warnings.push("non-positive saturation current, using default 1e-16".to_string());
        m.is = 1e-16;
    }
    Ok(ModelDef::Bjt(m))
}

/// Parse one JFET model line (type `njf`/`pjf`, R8).
fn parse_model_jfet(
    type_tok: &str,
    name: &str,
    params: &[String],
    line: u32,
    opts: &Options,
    param_ctx: &ParamContext,
) -> Result<ModelDef> {
    let line_str = rejoin(&format!("{name} {type_tok}"), params);
    let mut type_ = if type_tok.eq_ignore_ascii_case("pjf") {
        -1
    } else {
        1
    };
    let mut m = JfetModel::s2_defaults(type_, opts.tnom);
    let mut level: Option<i32> = None;
    let mut tokens = Tokens::new(params, line, &line_str, LineKind::Model, param_ctx);
    while let Some(token) = tokens.peek() {
        let (bare, inline) = split_token(token);
        tokens.advance();
        // Parameter names match case-insensitively (R7); errors quote `token`.
        let bare_lc = bare.to_ascii_lowercase();
        match bare_lc.as_str() {
            "njf" => {
                flag_value(inline, param_ctx, line)?;
                type_ = 1;
            }
            "pjf" => {
                flag_value(inline, param_ctx, line)?;
                type_ = -1;
            }
            "vto" | "vt0" => m.vt0 = tokens.real(inline)?,
            "beta" => m.beta = tokens.real(inline)?,
            "lambda" => m.lambda = tokens.real(inline)?,
            "rd" => m.rd = tokens.real(inline)?,
            "rs" => m.rs = tokens.real(inline)?,
            "pb" => m.pb = tokens.real(inline)?,
            "is" => m.is = tokens.real(inline)?,
            "n" => m.n = tokens.real(inline)?,
            "fc" => m.fc = tokens.real(inline)?,
            "b" => m.b = tokens.real(inline)?,
            "tnom" | "tref" => m.tnom = tokens.real(inline)? + C_TO_K,
            "tcv" => m.tcv = tokens.real(inline)?,
            "vtotc" => m.vtotc = Some(tokens.real(inline)?),
            "bex" => m.bex = tokens.real(inline)?,
            "betatce" => m.betatce = Some(tokens.real(inline)?),
            "xti" => m.xti = Some(tokens.real(inline)?),
            "eg" => m.eg = tokens.real(inline)?,
            "kf" => m.kf = tokens.real(inline)?,
            "af" => m.af = tokens.real(inline)?,
            "nlev" => m.nlev = tokens.int(inline)? as f64,
            "gdsnoi" => m.gdsnoi = tokens.real(inline)?,
            "cgs" => m.cgs = tokens.real(inline)?,
            "cgd" => m.cgd = tokens.real(inline)?,
            "level" => {
                let v = tokens.real(inline)?;
                if level.is_none() {
                    level = Some(level_from_value(v));
                }
            }
            // Rule 2 (accepted, discarded — C discards `m` on model lines).
            "m" => {
                tokens.real(inline)?;
            }
            // Rule 3: instance defaults (first occurrence wins).
            "area" => set_first(&mut m.def_area, tokens.real(inline)?),
            "off" => {
                flag_value(inline, param_ctx, line)?;
                m.def_off = true;
            }
            "ic" => set_first(&mut m.def_ic, tokens.real(inline)?),
            "ic-vds" => set_first(&mut m.def_ic_vds, tokens.real(inline)?),
            "ic-vgs" => set_first(&mut m.def_ic_vgs, tokens.real(inline)?),
            "temp" => set_first(&mut m.def_temp, tokens.real(inline)?),
            "dtemp" => set_first(&mut m.def_dtemp, tokens.real(inline)?),
            _ => return Err(model_rule45(token, &bare_lc, JFET_MODEL_RULE4, line)),
        }
    }
    // Post-loop: final type (last flag wins), then the level dispatch (R8:
    // only absent/0/1 select the JFET module; one message for everything
    // else — recorded divergence from C's separate JFET2/other errors).
    m.type_ = type_;
    match level {
        None | Some(0) | Some(1) => {}
        Some(lv) => {
            return Err(Error::at(
                format!("jfet model level {lv} not supported"),
                line,
            ));
        }
    }
    Ok(ModelDef::Jfet(m))
}

/// Parse one switch model line (type `sw`).
fn parse_model_switch(
    name: &str,
    type_tok: &str,
    params: &[String],
    line: u32,
    param_ctx: &ParamContext,
) -> Result<ModelDef> {
    let line_str = rejoin(&format!("{name} {type_tok}"), params);
    let mut m = SwitchModel::s2_defaults();
    let mut tokens = Tokens::new(params, line, &line_str, LineKind::Model, param_ctx);
    while let Some(token) = tokens.peek() {
        let (bare, inline) = split_token(token);
        tokens.advance();
        // Parameter names match case-insensitively (R7); errors quote `token`.
        let bare_lc = bare.to_ascii_lowercase();
        match bare_lc.as_str() {
            "sw" => flag_value(inline, param_ctx, line)?,
            "vt" => m.vt = tokens.real(inline)?,
            "vh" => m.vh = tokens.real(inline)?,
            "ron" => m.ron = Some(tokens.real(inline)?),
            "roff" => m.roff = Some(tokens.real(inline)?),
            "level" | "m" => {
                tokens.real(inline)?;
            }
            "on" => {
                flag_value(inline, param_ctx, line)?;
                set_first_bool(&mut m.def_state, true);
            }
            "off" => {
                flag_value(inline, param_ctx, line)?;
                set_first_bool(&mut m.def_state, false);
            }
            _ => return Err(model_rule45(token, &bare_lc, SWITCH_MODEL_RULE4, line)),
        }
    }
    Ok(ModelDef::Switch(m))
}

/// Diode model line, rule 4: the C diode parameter table (model and
/// instance, aliases included) outside the S2 set.
const DIODE_MODEL_RULE4: &[&str] = &[
    "jsw",
    "isw",
    "rsw",
    "trs",
    "trs1",
    "trs2",
    "ns",
    "ttt1",
    "ttt2",
    "tm1",
    "tm2",
    "cjp",
    "cjsw",
    "php",
    "vjsw",
    "mjsw",
    "ikp",
    "tlev",
    "tlevc",
    "gap1",
    "gap2",
    "cta",
    "ctc",
    "ctp",
    "tpb",
    "tvj",
    "thphp",
    "jtun",
    "jtunsw",
    "ntun",
    "xtitun",
    "keg",
    "kf",
    "af",
    "fcs",
    "tcv",
    "tbv1",
    "cond",
    "isr",
    "nr",
    "vp",
    "qpscale",
    "rth0",
    "cth0",
    "fv_max",
    "bv_max",
    "id_max",
    "te_max",
    "pd_max",
    "lm",
    "lp",
    "wm",
    "wp",
    "xom",
    "xoi",
    "xm",
    "xp",
    "xw",
    "temp",
    "dtemp",
    "perim",
    "w",
    "l",
    "thermal",
    "sens_area",
    "vd",
    "id",
    "c",
    "gd",
    "cd",
    "cdsw",
    "charge",
    "qd",
    "capcur",
    "p",
    "sens_dc",
    "sens_real",
    "sens_imag",
    "sens_mag",
    "sens_ph",
    "sens_cplx",
];

/// Diode instance line, rule 4: the C diode instance table outside the S2
/// set.
pub(crate) const DIODE_INST_RULE4: &[&str] = &[
    "temp",
    "dtemp",
    "pj",
    "perim",
    "w",
    "l",
    "lm",
    "lp",
    "wm",
    "wp",
    "thermal",
    "sens_area",
    "vd",
    "id",
    "c",
    "gd",
    "cd",
    "cdsw",
    "charge",
    "qd",
    "capcur",
    "p",
    "sens_dc",
    "sens_real",
    "sens_imag",
    "sens_mag",
    "sens_ph",
    "sens_cplx",
];

/// BJT model line, rule 4: the C BJT parameter table (model and instance,
/// aliases included) outside the S2 set.
const BJT_MODEL_RULE4: &[&str] = &[
    "type",
    "irb",
    "rbm",
    "xtf",
    "vtf",
    "itf",
    "ptf",
    "kf",
    "af",
    "rco",
    "vo",
    "gamma",
    "qco",
    "transtimevbcfact",
    "excessphasefactor",
    "tbf1",
    "tbf2",
    "tbr1",
    "tbr2",
    "tikf1",
    "tikf2",
    "tikr1",
    "tikr2",
    "tirb1",
    "tirb2",
    "tnc1",
    "tnc2",
    "tne1",
    "tne2",
    "tnf1",
    "tnf2",
    "tnr1",
    "tnr2",
    "trb1",
    "trb",
    "trb2",
    "trc1",
    "trc",
    "trc2",
    "tre1",
    "tre",
    "tre2",
    "trm1",
    "trm2",
    "tvaf1",
    "tvaf2",
    "tvar1",
    "tvar2",
    "ctc",
    "cte",
    "cts",
    "tvjc",
    "tvje",
    "tvjs",
    "titf1",
    "titf2",
    "ttf1",
    "ttf2",
    "ttr1",
    "ttr2",
    "tmje1",
    "tmje2",
    "tmjc1",
    "tmjc2",
    "tmjs1",
    "tmjs2",
    "tns1",
    "tns2",
    "tis1",
    "tis2",
    "tise1",
    "tise2",
    "tisc1",
    "tisc2",
    "tiss1",
    "tiss2",
    "quasimod",
    "vg",
    "cn",
    "d",
    "vbe_max",
    "vbc_max",
    "vce_max",
    "pd_max",
    "ic_max",
    "ib_max",
    "te_max",
    "rth0",
    "sens_area",
    "colnode",
    "basenode",
    "emitnode",
    "substnode",
    "colprimenode",
    "colcxnode",
    "baseprimenode",
    "emitprimenode",
    "ib",
    "ie",
    "vbe",
    "vbc",
    "gm",
    "gpi",
    "gmu",
    "gx",
    "go",
    "geqcb",
    "gcsub",
    "gdsub",
    "geqbx",
    "cpi",
    "cmu",
    "cbx",
    "cqbe",
    "cqbc",
    "cqsub",
    "cqbx",
    "cexbc",
    "ft",
    "qbe",
    "qbc",
    "qsub",
    "qbx",
    "p",
    "sens_dc",
    "sens_real",
    "sens_imag",
    "sens_mag",
    "sens_ph",
    "sens_cplx",
    "temp",
    "dtemp",
    "collectorconduct",
    "emitterconduct",
];

/// BJT instance line, rule 4: the C BJT instance table outside the S2 set.
pub(crate) const BJT_INST_RULE4: &[&str] = &[
    "sens_area",
    "colnode",
    "basenode",
    "emitnode",
    "substnode",
    "colprimenode",
    "colcxnode",
    "baseprimenode",
    "emitprimenode",
    "ib",
    "ie",
    "vbe",
    "vbc",
    "gm",
    "gpi",
    "gmu",
    "gx",
    "go",
    "geqcb",
    "gcsub",
    "gdsub",
    "geqbx",
    "cpi",
    "cmu",
    "cbx",
    "cqbe",
    "cqbc",
    "cqsub",
    "cqbx",
    "cexbc",
    "ft",
    "qbe",
    "qbc",
    "qsub",
    "qbx",
    "p",
    "sens_dc",
    "sens_real",
    "sens_imag",
    "sens_mag",
    "sens_ph",
    "sens_cplx",
    "temp",
    "dtemp",
    "collectorconduct",
    "emitterconduct",
];

/// Switch model line, rule 4: the C switch parameter table outside the S2
/// set.
const SWITCH_MODEL_RULE4: &[&str] = &[
    "gon",
    "goff",
    "pos_node",
    "neg_node",
    "cont_p_node",
    "cont_n_node",
    "i",
    "p",
];

/// Switch instance line, rule 4: the C switch instance table outside the
/// S2 set.
pub(crate) const SWITCH_INST_RULE4: &[&str] = &[
    "vt",
    "vh",
    "ron",
    "roff",
    "pos_node",
    "neg_node",
    "cont_p_node",
    "cont_n_node",
    "i",
    "p",
];

/// JFET model line, rule 4 (R8): the C JFET model-table entries outside
/// the accepted set (`type`, `gd`, `gs`) plus the read-only instance names.
/// `is` is a valid model parameter (caught by rule 1); `temp`/`dtemp` are
/// rule-3 defaults; `m`/`level` are rule 2.
const JFET_MODEL_RULE4: &[&str] = &[
    "type",
    "gd",
    "gs",
    "drain-node",
    "gate-node",
    "source-node",
    "drain-prime-node",
    "source-prime-node",
    "vgs",
    "vgd",
    "ig",
    "id",
    "igd",
    "gm",
    "gds",
    "ggs",
    "ggd",
    "qgs",
    "qgd",
    "cqgs",
    "cqgd",
    "p",
];

/// JFET instance line, rule 4 (R8): the C JFET instance table outside the
/// accepted set (the read-only names only; `temp`/`dtemp`/`m`/`area`/`off`
/// /`ic`/`ic-vds`/`ic-vgs` are accepted instance parameters).
pub(crate) const JFET_INST_RULE4: &[&str] = &[
    "drain-node",
    "gate-node",
    "source-node",
    "drain-prime-node",
    "source-prime-node",
    "vgs",
    "vgd",
    "ig",
    "id",
    "igd",
    "gm",
    "gds",
    "ggs",
    "ggd",
    "qgs",
    "qgd",
    "cqgs",
    "cqgd",
    "p",
];
