//! Diagnostic: run the Lumex bench fixture with `.tran` under default options.
//!
//! Replaces the fixture's single `.op` line with a `.tran` directive and
//! reports whether the run completes or collapses (and at which simulated
//! time, via the progress callback). The fixture is valid UTF-8 (µ = U+00B5,
//! encoded `C2 B5`), so it is read as a UTF-8 string.
//!
//! This is the R24 end-to-end benchmark slot; run explicitly:
//! `cargo test -p rgspice-core --release -- --ignored --nocapture lumex`

use std::time::Instant;

fn fixture_with_tran(tran: &str) -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/lumex-bench.net");
    let text = std::fs::read_to_string(path).expect("read fixture (UTF-8)");
    let out = text.replace(".op\r\n", &format!("{tran}\r\n"));
    assert_ne!(out.len(), text.len(), "the `.op` line was not replaced");
    assert_eq!(out.matches(tran).count(), 1, "exactly one `.tran` inserted");
    out
}

#[test]
#[ignore = "R24 diagnostic: dump the Tstop=0.29 all-node trajectory for the C drift comparison"]
fn lumex_traj_005() {
    // R24 diagnostic: Tstop overridable via env so we can dump the trajectory
    // up to just short of the collapse point (e.g. 0.072) and compare with C.
    let tstop = std::env::var("RGSPICE_LUMEX_TSTOP").unwrap_or_else(|_| "0.29".to_string());
    let input = fixture_with_tran(&format!(".tran 100u {tstop} 0"));
    let t0 = Instant::now();
    let result = rgspice_core::simulate(&input);
    let wall = t0.elapsed().as_secs_f64();
    match result {
        Ok(r) => {
            let mut out = String::from("time");
            for w in &r.waveforms {
                out.push_str(&format!("\t{}", w.name));
            }
            out.push('\n');
            for i in 0..r.times.len() {
                out.push_str(&format!("{}", r.times[i]));
                for w in &r.waveforms {
                    out.push_str(&format!("\t{}", w.points[i]));
                }
                out.push('\n');
            }
            let path = format!(
                r"C:\Users\simon\AppData\Local\Temp\opencode\r24-ngspice\lumex-rgspice-all-{tstop}.tsv"
            );
            std::fs::write(&path, out).expect("write dump");
            println!(
                "COMPLETED: {} waveforms, {} points, wall {:.2}s",
                r.waveforms.len(),
                r.times.len(),
                wall
            );
        }
        Err(e) => println!("COLLAPSED: {} | wall {:.2}s", e.message, wall),
    }
}

#[test]
#[ignore = "end-to-end Lumex benchmark — run explicitly in release"]
fn lumex_tran_default_options() {
    // Tstop overridable via env so the R24 acceptance run (Tstop=5) can reuse
    // this no-dump path (pure wall time + waveform range, no TSV formatting).
    let tstop = std::env::var("RGSPICE_LUMEX_TSTOP").unwrap_or_else(|_| "1".to_string());
    let input = fixture_with_tran(&format!(".tran 100u {tstop} 0"));
    let mut last_t = 0.0;
    let mut last_points = 0usize;
    let t0 = Instant::now();
    let result = rgspice_core::simulate_with_progress(&input, &mut |p| {
        last_t = p.time;
        last_points = p.points;
    });
    let wall = t0.elapsed().as_secs_f64();
    match result {
        Ok(r) => {
            println!("COMPLETED: {} waveforms, {} timepoints, wall {:.2}s", r.waveforms.len(), r.times.len(), wall);
            // Report the plate-node waveform range + mean (node names as parsed).
            // R24 acceptance target: v9_p in 10.2 .. 631.4 V, mean ≈ 316.9 V.
            for w in &r.waveforms {
                if w.name.to_lowercase().contains("9_p") {
                    let (mn, mx, sum) = w.points.iter().fold(
                        (f64::MAX, f64::MIN, 0.0),
                        |(a, b, s), &v| (a.min(v), b.max(v), s + v),
                    );
                    let mean = sum / w.points.len() as f64;
                    println!("  {} range: {:.3} .. {:.3} V, mean {:.3} V (n={})", w.name, mn, mx, mean, w.points.len());
                }
            }
        }
        Err(e) => {
            println!("COLLAPSED: {} | last progress t≈{:.4}s ({} points) | wall {:.2}s", e.message, last_t, last_points, wall);
        }
    }
}