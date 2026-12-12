mod support;
use support::Lock;

use std::fs;
use std::io::Write;
use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

const CONF: &str = "/data/adb/modules/chgctl/config.toml";
const KO: &str = "/data/adb/modules/chgctl/chgctl.ko";
const P: &str = "/sys/module/chgctl/parameters";
const BAT: &str = "/sys/class/power_supply/battery";
const BMS: &str = "/sys/class/power_supply/bms";
const LIFE_LOCK: &str = "/data/adb/modules/chgctl/.lifecycle.lock";
const STOP: &str = "/data/adb/modules/chgctl/.stopped";
const PDV: &str = "/sys/class/Charging_Adapter/pd_adapter/usbpd_verifed";
const FWP: &str = "/sys/module/mtk_charger_framework/parameters";
const CHG: &str = "/sys/devices/platform/charger";
const PROC: &str = "/proc/chgctl";

fn rd(path: &str) -> String {
    fs::read_to_string(path)
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "-".to_string())
}

fn wr(path: &str, val: &str) -> bool {
    match fs::write(path, format!("{}\n", val)) { Ok(()) => true, Err(e) => { let _ = writeln!(std::io::stderr(), "write {}: {}", path, e); false } }
}

fn after<'a>(line: &'a str, pat: &str) -> Option<&'a str> {
    line.find(pat).map(|i| &line[i + pat.len()..])
}

fn word(s: &str) -> String {
    s.split(' ').next().unwrap_or("-").to_string()
}

fn int_or(s: &str, dflt: i64) -> i64 {
    s.trim().parse::<i64>().unwrap_or(dflt)
}

fn f64_or(s: &str, dflt: f64) -> f64 {
    s.trim().parse::<f64>().unwrap_or(dflt)
}

fn toml_get(text: &str, key: &str) -> Option<String> { support::value(text, key) }
fn toml_set(key: &str, val: &str) -> Result<(), String> {
    save_config_at(CONF, key, val)
}
fn save_config_at(path: &str, key: &str, val: &str) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| format!("persistence failed: read config: {}; runtime may already have changed; config not overwritten", e))?;
    let candidate = support::update(&text, key, val);
    support::atomic_write(path, &candidate).map_err(|e| format!("save config (runtime may already have changed): {}", e))?;
    validate_config(&candidate).map_err(|e| format!("requested setting saved; runtime may already have changed, but remaining config is invalid: {}", e))
}

const STATE_LOCK: &str = "/data/adb/modules/chgctl/.state.lock";

fn kick() {
    let _ = fs::write(format!("{}/uevent", BAT), "change\n");
    let _ = fs::write(format!("{}/uevent", BMS), "change\n");
}

struct Proc {
    raw: String, rcyc: String, out: String,
    rw: String, crw: String, thermal_rw: String, tnul: String,
    stcap: String, stapp: String, sttbl: String, storg: String,
    cstate: String,
    

    fhook: String,
    ovh: String,  
    ovn: String,  
}

fn parse_proc() -> Proc {
    parse_proc_text(&fs::read_to_string(PROC).unwrap_or_default())
}

fn parse_proc_text(text: &str) -> Proc {
    let mut p = Proc {
        raw: "-".into(), rcyc: "-".into(), out: "-".into(),
        rw: "0".into(), crw: "0".into(), thermal_rw: "0".into(), tnul: "-".into(),
        stcap: "no".into(), stapp: "0".into(), sttbl: "-".into(), storg: "-".into(),
        cstate: "-1".into(),
        fhook: "-1".into(),
        ovh: "-1".into(),
        ovn: "0".into(),
    };
    for line in text.lines() {
        if let Some(v) = after(line, "raw_temp bms=") {
            p.raw = word(v);
        } else if let Some(v) = after(line, "raw_cycle=") {
            p.rcyc = word(v);
        } else if let Some(v) = after(line, "last_out=") {
            p.out = word(v);
        } else if line.contains("temp_rewrites=") {
            if let Some(v) = after(line, "temp_rewrites=") { p.rw = word(v); }
            if let Some(v) = after(line, "cycle_rewrites=") { p.crw = word(v); }
            if let Some(v) = after(line, "thermal_ignored=") { p.thermal_rw = word(v); }
            if let Some(v) = after(line, "taper_nulled=") { p.tnul = word(v); }
        } else if line.contains("charger_state=") {
            if let Some(v) = after(line, "charger_state=") { p.cstate = word(v); }
        } else if line.contains("captured=") {
            if let Some(v) = after(line, "captured=") { p.stcap = word(v); }
            if let Some(v) = after(line, "applied=") { p.stapp = word(v); }
        } else if let Some(v) = after(line, "table=") {
            p.sttbl = v.to_string();
        } else if let Some(v) = after(line, "orig=") {
            p.storg = v.to_string();
        } else if let Some(v) = after(line, "fcc_hook=") {
            p.fhook = word(v);
        } else if line.contains("ov_rewrites=") {
            if let Some(v) = after(line, "ov_rewrites=") { p.ovn = word(v); }
        }
        

        if let Some(v) = after(line, "ov_hook=") {
            if line.contains("ov_w0=") { p.ovh = word(v); }
        }
    }
    p
}

fn reported_raw_cycle(loaded: bool, raw: &str, battery: &str) -> String {
    if !loaded && raw == "-" { battery.to_owned() } else { raw.to_owned() }
}

fn prop_from(paths: &[&str], key: &str) -> Option<String> {
    for path in paths {
        if let Ok(text) = fs::read_to_string(path) {
            for line in text.lines() {
                let line = line.trim();
                if let Some(rest) = line.strip_prefix(key) {
                    let rest = rest.trim();
                    if let Some(v) = rest.strip_prefix('=') {
                        let v = v.trim();
                        if !v.is_empty() { return Some(v.to_string()); }
                    }
                }
            }
        }
    }
    None
}
fn device_info() -> &'static str {
    static CACHE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        let model = prop_from(
            &["/odm/etc/build.prop", "/product/etc/build.prop", "/system/build.prop"],
            "ro.product.odm.marketname")
            .or_else(|| prop_from(&["/odm/etc/build.prop"], "ro.product.odm.model"))
            .unwrap_or_else(|| "unknown".into());
        let os = prop_from(&["/mi_ext/etc/build.prop"], "ro.mi.os.version.name")
            .map(|v| v.trim_start_matches("OS").to_string())  
            .unwrap_or_else(|| String::new());
        let rel = prop_from(&["/product/etc/build.prop", "/system/build.prop"], "ro.product.build.version.release")
            .or_else(|| prop_from(&["/system/build.prop"], "ro.build.version.release"))
            .unwrap_or_else(|| "Android".into());
        if os.is_empty() { format!("{} · Android {}", model, rel) }
        else { format!("{} · HyperOS {} · Android {}", model, os, rel) }
    })
}

fn cmd_get() -> Result<(), String> {
    
    let cfg_text = fs::read_to_string(CONF).map_err(|e| format!("read config: {}", e))?;
    validate_config(&cfg_text)?;
    let cfg_i64 = |key: &str, default: i64| toml_get(&cfg_text, key).and_then(|v| v.parse::<i64>().ok()).unwrap_or(default);
    let cfg_f64 = |key: &str, default: f64| toml_get(&cfg_text, key).and_then(|v| v.parse::<f64>().ok()).unwrap_or(default);
    let cfg_bool = |key: &str, default: bool| toml_get(&cfg_text, key).map(|v| v == "true" || v == "1").unwrap_or(default);
    let loaded = Path::new("/sys/module/chgctl").exists();
    let p = parse_proc();

let (tm, tc, tf, tx, conly, fc, flat, force_fcc_v, tign, ptap, vrb, pff, ptb, pft, swg, swm) = if loaded {        (
            rd(&format!("{}/temp_mode", P)), rd(&format!("{}/temp_cap", P)),
            rd(&format!("{}/temp_floor", P)), rd(&format!("{}/temp_fixed", P)),
            rd(&format!("{}/charge_only", P)),
            rd(&format!("{}/fake_cycle", P)), rd(&format!("{}/flatten_step", P)), rd(&format!("{}/force_fcc", P)),
            rd(&format!("{}/thermal_ignore", P)), rd(&format!("{}/pdm_taper_off", P)),
            rd(&format!("{}/verbose", P)), rd(&format!("{}/pdm_fcc_force", P)),
            rd(&format!("{}/pdm_tune_boost", P)),
            rd(&format!("{}/pdm_fcc_target", P)),
            rd(&format!("{}/pdm_swcv_guard", P)),
            rd(&format!("{}/pdm_swcv_max", P)),
        )
    } else {
        (
            cfg_i64("mode", 0).to_string(),
            ((cfg_f64("clamp_max", 42.0) * 10.0).round() as i64).to_string(),
            ((cfg_f64("clamp_min", 0.0) * 10.0).round() as i64).to_string(),
            ((cfg_f64("fixed", 30.0) * 10.0).round() as i64).to_string(),
            if cfg_bool("charge_only", false) { "1".to_string() } else { "0".to_string() },
            cfg_i64("fake", -1).to_string(),
            if cfg_bool("flatten", false) { "1".to_string() } else { "0".to_string() },
            cfg_i64("force_fcc", 0).to_string(),
            if cfg_bool("thermal_ignore", false) { "1".to_string() } else { "0".to_string() },
            if cfg_bool("pdm_taper_off", false) { "1".to_string() } else { "0".to_string() },
            if cfg_bool("verbose", false) { "1".to_string() } else { "0".to_string() },
            cfg_i64("pdm_fcc_force", 0).to_string(),
            cfg_i64("pdm_tune_boost", 1).to_string(),
            cfg_i64("pdm_fcc_target", 0).to_string(),
            if cfg_bool("pdm_swcv_guard", false) { "1".to_string() } else { "0".to_string() },
            cfg_i64("pdm_swcv_max", 4450).to_string(),
        )
    };

    let st = rd(&format!("{}/status", BAT));
    let soc = rd(&format!("{}/capacity", BAT));
    let cur = rd(&format!("{}/current_now", BAT));
    let volt = rd(&format!("{}/voltage_now", BAT));
    let tbat = rd(&format!("{}/temp", BAT));
    let cbat = rd(&format!("{}/cycle_count", BAT));
    let ccc = rd(&format!("{}/constant_charge_current", BAT));
    let cl = rd(&format!("{}/charge_control_limit", BAT));
    let tbms = rd(&format!("{}/temp", BMS));
    let cbms = rd(&format!("{}/cycle_count", BMS));
    let gsoc = rd(&format!("{}/capacity", BMS));
    let rsoc = rd(&format!("{}/rsoc", BMS));
    let uis = rd(&format!("{}/uisoc", BMS));
    let rm = rd(&format!("{}/rm", BMS));
    let fcc = rd(&format!("{}/fcc", BMS));
    let soh = rd(&format!("{}/soh", BMS));
    let res = rd(&format!("{}/resistance", BMS));
    let des = rd(&format!("{}/charge_full_design", BAT));
    let pdvt = rd(PDV);
    let lfc = rd(&format!("{}/low_fast_high_temp_curr", FWP));
    let lfs = rd(&format!("{}/low_fast_cooldown_soc", FWP));

    let des_mah = int_or(&des, 0) / 1000;
    let health = if int_or(&fcc, 0) > 0 && des_mah > 0 {
        let v = int_or(&fcc, 0) * 100 / des_mah;
        if !(30..=115).contains(&v) { "-".to_string() } else { v.to_string() }
    } else {
        "-".to_string()
    };
    let resmo = if int_or(&res, 0) > 0 {
        (int_or(&res, 0) / 1000).to_string()
    } else {
        "-".to_string()
    };

    
    let app_rules_json = app_rules_text(&cfg_text);

    let fields: Vec<(&str, String)> = vec![
        ("guard_heartbeat", rd("/data/adb/modules/chgctl/guard.status")),
        ("guard_age", match support::heartbeat_age("/data/adb/modules/chgctl/guard.status") { Some(a) => a.to_string(), None => "-1".to_string() }),
        ("loaded", if loaded { "yes".to_string() } else { "no".to_string() }),
        ("temp_mode", tm), ("temp_cap", tc), ("temp_floor", tf), ("temp_fixed", tx),
        ("charge_only", conly),
        ("fake_cycle", fc), ("raw_temp", p.raw), ("out_temp", p.out),
        ("temp_rw", p.rw.clone()), ("cycle_rw", p.crw), ("raw_cycle", reported_raw_cycle(loaded, &p.rcyc, &cbat)),
        ("flatten", flat), ("force_fcc", force_fcc_v.clone()), ("thermal_ignore", tign.clone()), ("pdm_taper", ptap), ("taper_nulled", p.tnul), ("thermal_rw", p.thermal_rw), ("pdm_fcc_force", pff), ("pdm_tune_boost", ptb), ("pdm_fcc_target", pft), ("pdm_swcv_guard", swg), ("pdm_swcv_max", swm), ("tgt_on", cfg_f64("tgt_on", 45.0).to_string()), ("tgt_off", cfg_f64("tgt_off", 48.0).to_string()), ("app_rules", app_rules_json),
        ("step_captured", p.stcap), ("step_applied", p.stapp),
        ("step_table", p.sttbl), ("step_orig", p.storg),
        ("charger_state", p.cstate),
        ("fcc_hook", p.fhook),
        ("rsoc", rsoc), ("gauge_soc", gsoc), ("ui_soc", uis), ("sys_soc", soc.clone()),
        ("rm_mah", rm), ("fcc_mah", fcc), ("design_mah", des_mah.to_string()),
        ("health", health), ("soh", soh), ("dcir", resmo),
        ("chg_status", st), ("soc", soc), ("current", cur), ("voltage", volt),
        ("temp_bat", tbat), ("cycle_bat", cbat), ("temp_bms", tbms), ("cycle_bms", cbms),
        ("ccc", ccc), ("ctrl_limit", cl), ("pd_verified", pdvt), ("pps_auto", cfg_bool("pps_auto", false).to_string()),
        ("sc_tuisoc", rd(&format!("{}/sc_tuisoc", CHG))), ("sc_tuisoc_cfg", cfg_i64("sc_tuisoc", -1).to_string()),
        ("low_fast_curr", lfc), ("low_fast_soc", lfs),
        ("ov_guard", rd(&format!("{}/ov_guard", P))), ("ov_w0", rd(&format!("{}/ov_w0", P))), ("ov_hook", p.ovh), ("ov_rewrites", p.ovn),
        ("allow_21v", rd(&format!("{}/allow_21v", P))),
        ("device_os", device_info().to_string()),
        ("verbose", vrb),
    ];
    let mut out = String::with_capacity(1100);
    out.push('{');
    for (i, (k, v)) in fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!("{}:{}", support::json(k), support::json(v)));
    }
    out.push_str("}\n");
    print!("{}", out);
    Ok(())
}

fn app_rules_text(text: &str) -> String {
    let mut rules = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            if let Some(pkg) = key.strip_prefix("app.") {
                if !seen.insert(key) { continue; }
                if let Ok(v) = value.trim().parse::<f64>() {
                    if v.is_finite() && (35.0..=55.0).contains(&v) { rules.push(format!("{}:{}", pkg, v)); }
                }
            }
        }
    }
    rules.join(",")
}
fn guard_write_needed(config: &str, cur: i64, target: i64) -> bool {
    let enabled = toml_get(config, "pdm_fcc_target").and_then(|v| v.parse::<i64>().ok()).unwrap_or(0) > 0;
    enabled && cur > 0 && cur != target && (350..=550).contains(&target)
}
fn rule_target(default: f64, rule: f64) -> f64 {
    if rule.is_finite() && (35.0..=55.0).contains(&rule) { rule } else { default }
}
fn number(v: &str, min: f64, max: f64, integer: bool) -> Result<(), String> {
    let n = v.parse::<f64>().map_err(|_| format!("invalid number: {}", v))?;
    if !n.is_finite() || n < min || n > max || (integer && (n.fract() != 0.0 || v.parse::<i64>().is_err())) { return Err(format!("out of range/type: {}", v)); }
    Ok(())
}
fn target_number(v: &str, scale: f64, integer: bool) -> Result<(), String> {
    number(v, 0., 55. * scale, integer)?;
    let n = v.parse::<f64>().map_err(|e| e.to_string())?;
    if n != 0. && n < 35. * scale { return Err("target must be 0 (off) or 35..55 C".into()); }
    Ok(())
}
fn validate_input(key: &str, v: &str) -> Result<(), String> {
    match key {
        "temp_mode" => number(v, 0., 2., true),
        "temp_cap" | "temp_floor" => number(v, 0., 90., false),
        "temp_fixed" => number(v, -20., 90., false),
        "tgt_on" | "tgt_off" => number(v, 35., 55., false),
        "pdm_fcc_target" => target_number(v, 1., false),
        "pdm_swcv_max" => number(v, 4200., 4500., true),
        "ov_guard" => if matches!(v, "0" | "1" | "true" | "false") { Ok(()) } else { Err("expected 0/1/true/false".into()) },
        "allow_21v" => if matches!(v, "0" | "1" | "true" | "false") { Ok(()) } else { Err("expected 0/1/true/false".into()) },
        "ov_w0" => number(v, 0., 4600., true),
        "pdm_tune_boost" => number(v, 1., 8., true),
        "force_fcc" => {
            number(v, 0., 30000., true)?;
            if v.parse::<i64>().map_err(|e| e.to_string())? == 0 { Ok(()) } else { number(v, 100., 30000., true) }
        }
        "pdm_fcc_force" => number(v, 0., 30000., true),
        "fake_cycle" => number(v, -1., 10000., true),
        "sc_tuisoc" => number(v, -1., 100., true),
        "charge_control_limit" => number(v, -1., i32::MAX as f64, true),
        "pps_auto" => if matches!(v, "true" | "false") { Ok(()) } else { Err("expected true/false".into()) },
        "charge_only" | "flatten_step" | "pdm_taper" | "thermal_ignore" | "verbose" | "pdm_swcv_guard" => {
            if matches!(v, "0" | "1" | "true" | "false") { Ok(()) } else { Err("expected boolean".into()) }
        }
        "app_temp" => {
            let parts: Vec<_> = v.split_whitespace().collect();
            if parts.len() != 2 || parts[0].is_empty() || !parts[0].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_') { return Err("invalid application rule".into()); }
            if parts[1].parse::<f64>() == Ok(0.0) { Ok(()) } else { number(parts[1], 35., 55., false) }
        }
        _ => Err(format!("unknown key: {}", key)),
    }
}
fn validate_config(text: &str) -> Result<(), String> {
    for line in text.lines() {
        let l = line.split('#').next().unwrap_or("").trim();
        if l.is_empty() || l.starts_with('[') { continue; }
        let (key, value) = l.split_once('=').ok_or_else(|| format!("invalid config line: {}", l))?;
        let (key, value) = (key.trim(), value.trim());
        let r = match key {
            "pdm_fcc_target" => target_number(value, 10., true),
            "mode" if value == "-1" => Ok(()),
            "mode" => validate_input("temp_mode", value),
            "clamp_max" => validate_input("temp_cap", value),
            "clamp_min" => validate_input("temp_floor", value),
            "fixed" => validate_input("temp_fixed", value),
            "fake" => validate_input("fake_cycle", value),
            "flatten" => validate_input("flatten_step", value),
            "pdm_taper_off" => validate_input("pdm_taper", value),
            "pd_verifed" => Ok(()), 
            k if k.starts_with("app.") => validate_input("app_temp", &format!("{} {}", &k[4..], value)),
            
            k if matches!(k, "ov_guard" | "ov_w0" | "pps_auto" | "force_fcc" | "pdm_fcc_force" | "tgt_on" | "tgt_off" | "pdm_tune_boost" | "pdm_swcv_max" | "charge_only" | "thermal_ignore" | "verbose" | "pdm_swcv_guard" | "sc_tuisoc" | "charge_control_limit") => validate_input(k, value),
            _ => Ok(()),
        };
        r.map_err(|e| format!("config {}: {}", key, e))?;
    }
    let cap = toml_get(text, "clamp_max").and_then(|v| v.parse::<f64>().ok()).unwrap_or(42.);
    let floor = toml_get(text, "clamp_min").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.);
    validate_bounds((cap * 10.).round() as i64, (floor * 10.).round() as i64)?;
    Ok(())
}
fn validate_bounds(cap: i64, floor: i64) -> Result<(), String> {
    if !(0..=1000).contains(&cap) || !(0..=1000).contains(&floor) || (cap != 0 && floor != 0 && floor > cap) {
        Err("temperature bounds require 0..100 C and floor <= cap when both enabled".into())
    } else { Ok(()) }
}

fn explicit_close(key: &str, val: &str) -> bool {
    match key {
        "temp_mode" | "pdm_fcc_force" | "pdm_fcc_target" => val.parse::<f64>() == Ok(0.0),
        "pps_auto" | "flatten_step" | "pdm_taper" | "thermal_ignore" | "verbose" | "pdm_swcv_guard" => matches!(val, "0" | "false"),
        "fake_cycle" => val == "-1",
        "pdm_tune_boost" => val == "1",
        _ => false,
    }
}
fn config_edit(key: &str, val: &str) -> (String, String) {
    let mapped = match key {
        "temp_mode" => "mode", "temp_cap" => "clamp_max", "temp_floor" => "clamp_min",
        "temp_fixed" => "fixed", "fake_cycle" => "fake", "flatten_step" => "flatten",
        "pdm_taper" => "pdm_taper_off", _ => key,
    };
    if key == "app_temp" {
        let mut parts = val.split_whitespace();
        return (format!("app.{}", parts.next().unwrap()), parts.next().unwrap().to_owned());
    }
    let value = if key == "pdm_fcc_target" { ((val.parse::<f64>().unwrap() * 10.).round() as i64).to_string() } else { val.to_owned() };
    (mapped.to_owned(), value)
}
fn preflight_set(config: Result<&str, &str>, key: &str, val: &str) -> Result<(), String> {
    validate_input(key, val)?;
    let closing = explicit_close(key, val);
    let text = match config {
        Ok(text) => text,
        Err(_) if closing => return Ok(()),
        Err(e) => return Err(format!("read config: {}", e)),
    };
    let (key, value) = config_edit(key, val);
    let candidate = support::update(text, &key, &value);
    match validate_config(&candidate) {
        Err(_) if closing => Ok(()),
        result => result,
    }
}

fn cmd_set(key: &str, val: &str) -> i32 {
    if let Err(e) = validate_input(key, val) { eprintln!("FAIL: {}", e); return 1; }
    let _lock = match Lock::acquire(STATE_LOCK, Duration::from_secs(5)) { Ok(l) => l, Err(e) => { eprintln!("state lock: {}", e); return 1; } };
    let config = fs::read_to_string(CONF).map_err(|e| e.to_string());
    if let Err(e) = preflight_set(config.as_deref().map_err(|e| e.as_str()), key, val) { eprintln!("FAIL: {}", e); return 1; }
    cmd_set_locked(key, val)
}
fn cmd_set_locked(key: &str, val: &str) -> i32 {
    if key.is_empty() || val.is_empty() {
        eprintln!("usage: chgctl set <key> <value>");
        return 1;
    }
    let loaded = Path::new("/sys/module/chgctl").exists();

    match key {
        "temp_mode" => {
            if loaded && !wr(&format!("{}/temp_mode", P), val) { eprintln!("FAIL"); return 1; }
            if let Err(e) = toml_set("mode", val) { eprintln!("FAIL: {}", e); return 1; }
            kick();
            println!("OK {}={}", key, val);
            0
        }
        "temp_cap" | "temp_floor" | "temp_fixed" => {
            let c = f64_or(val, f64::NAN);
            

            let lo = if key == "temp_fixed" { -20.0 } else { 0.0 };
            if c.is_nan() || c < lo || c > 90.0 {
                eprintln!("FAIL: {} out of range", key);
                return 1;
            }
            let v10 = (c * 10.0).round() as i64;
            let toml_key = match key {
                "temp_cap" => "clamp_max",
                "temp_floor" => "clamp_min",
                _ => "fixed",
            };
            if loaded && key != "temp_fixed" {
                let cap = if key == "temp_cap" { Ok(v10) } else { rd(&format!("{}/temp_cap", P)).parse::<i64>() };
                let floor = if key == "temp_floor" { Ok(v10) } else { rd(&format!("{}/temp_floor", P)).parse::<i64>() };
                if !matches!((cap, floor), (Ok(c), Ok(f)) if validate_bounds(c, f).is_ok()) { eprintln!("FAIL: actual temperature bounds unavailable or conflicting"); return 1; }
            }
            if loaded && !wr(&format!("{}/{}", P, key), &v10.to_string()) { eprintln!("FAIL"); return 1; }
            if let Err(e) = toml_set(toml_key, val) { eprintln!("FAIL: {}", e); return 1; }
            kick();
            println!("OK {}={} (param {})", key, val, v10);
            0
        }
        "charge_only" | "flatten_step" | "pdm_taper" | "thermal_ignore" | "verbose" => {
            let on = val == "1" || val == "true";
            let param = match key {
                "pdm_taper" => "pdm_taper_off",
                k => k,
            };
            let toml_key = match key {
                "charge_only" => "charge_only",
                "flatten_step" => "flatten",
                "pdm_taper" => "pdm_taper_off",
                "thermal_ignore" => "thermal_ignore",
                _ => "verbose",
            };
            if loaded && !wr(&format!("{}/{}", P, param), if on { "1" } else { "0" }) { eprintln!("FAIL"); return 1; }
            if let Err(e) = toml_set(toml_key, if on { "true" } else { "false" }) { eprintln!("FAIL: {}", e); return 1; }
            if key == "charge_only" { kick(); }
            println!("OK {}={}", key, val);
            0
        }
        "tgt_on" | "tgt_off" => {
            let c = f64_or(val, f64::NAN);
            if c.is_nan() || c < 35.0 || c > 55.0 { eprintln!("FAIL: range 35-55 C"); return 1; }
            if let Err(e) = toml_set(key, val) { eprintln!("FAIL: {}", e); return 1; }
            

            let live = rd(&format!("{}/pdm_fcc_target", P)).parse::<i64>().unwrap_or(-1);
            if live > 0 {
                let bl: i64 = rd("/sys/class/leds/lcd-backlight/brightness").parse().unwrap_or(-1);
                if (key == "tgt_on") == (bl > 0) {
                    let v10 = (c * 10.0).round() as i64;
                    if !wr(&format!("{}/pdm_fcc_target", P), &v10.to_string()) {
                        eprintln!("WARN: live 写入失败，guard 下个周期会按 config 重试");
                    }
                }
            }
            println!("OK {}={}C", key, val);
            0
        }
        "app_temp" => {
            
            let parts: Vec<&str> = val.split_whitespace().collect();
            if parts.len() != 2 { eprintln!("FAIL: app_temp <pkg> <temp|0>"); return 1; }
            let pkg = parts[0];
            let t = parts[1].parse::<f64>().unwrap_or(f64::NAN);
            if t.is_nan() { eprintln!("FAIL: bad temp"); return 1; }
            if t == 0.0 {
                if let Err(e) = toml_set(&format!("app.{}", pkg), "0") { eprintln!("FAIL: {}", e); return 1; }
                println!("OK app_temp {} removed", pkg);
            } else {
                if t < 35.0 || t > 55.0 { eprintln!("FAIL: range 35-55"); return 1; }
                if let Err(e) = toml_set(&format!("app.{}", pkg), parts[1]) { eprintln!("FAIL: {}", e); return 1; }
                println!("OK app_temp {}={}C", pkg, parts[1]);
            }
            0
        }
        "pdm_swcv_max" => {
            let v = int_or(val, 4450);
            if v < 4200 || v > 4500 { eprintln!("FAIL: range 4200-4500 mV (4400=养生,4500=极限)"); return 1; }
            if loaded && !wr(&format!("{}/pdm_swcv_max", P), &v.to_string()) { eprintln!("FAIL"); return 1; }
            if let Err(e) = toml_set("pdm_swcv_max", &v.to_string()) { eprintln!("FAIL: {}", e); return 1; }
            println!("OK pdm_swcv_max={}mV (4400=养护,4450=原厂,4500=压榨)", v);
            0
        }
        "ov_guard" => {
            
            let on = val == "1" || val == "true";
            if loaded && !wr(&format!("{}/ov_guard", P), if on { "1" } else { "0" }) { eprintln!("FAIL"); return 1; }
            if let Err(e) = toml_set("ov_guard", if on { "true" } else { "false" }) { eprintln!("FAIL: {}", e); return 1; }
            println!("OK ov_guard={}", on);
            0
        }
        "allow_21v" => {
            let on = val == "1" || val == "true";
            if loaded && !wr(&format!("{}/allow_21v", P), if on { "1" } else { "0" }) { eprintln!("FAIL"); return 1; }
            println!("OK allow_21v={} (21V APDO unlock on next plug-in)", on);
            0
        }
        "ov_w0" => {
            
            let v = int_or(val, 0);
            if v < 0 || v > 4600 { eprintln!("FAIL: range 0 or 4000-4600 mV"); return 1; }
            if v > 0 && v < 4000 { eprintln!("FAIL: range 0 or 4000-4600 mV"); return 1; }
            if loaded && !wr(&format!("{}/ov_w0", P), &v.to_string()) { eprintln!("FAIL"); return 1; }
            if let Err(e) = toml_set("ov_w0", &v.to_string()) { eprintln!("FAIL: {}", e); return 1; }
            println!("OK ov_w0={}{}", v, if v > 0 { " (alarm line +20)" } else { " (off)" });
            0
        }
        "pdm_swcv_guard" => {
            let on = val == "1" || val == "true";
            if loaded && !wr(&format!("{}/pdm_swcv_guard", P), if on { "1" } else { "0" }) { eprintln!("FAIL"); return 1; }
            if let Err(e) = toml_set("pdm_swcv_guard", if on { "true" } else { "false" }) { eprintln!("FAIL: {}", e); return 1; }
            println!("OK pdm_swcv_guard={} (sw_cv temp-downshift block)", on);
            0
        }
        "pdm_fcc_target" => {
            let c = f64_or(val, f64::NAN);
            if let Err(e) = target_number(val, 1., false) { eprintln!("FAIL: {}", e); return 1; }
            let v10 = (c * 10.0).round() as i64;
            if loaded && !wr(&format!("{}/pdm_fcc_target", P), &v10.to_string()) { eprintln!("FAIL"); return 1; }
            if let Err(e) = toml_set("pdm_fcc_target", &v10.to_string()) { eprintln!("FAIL: {}", e); return 1; }
            println!("OK pdm_fcc_target={}C (param {}, 0=off)", val, v10);
            

            if v10 > 0 && loaded && parse_proc().fhook == "0" {
                eprintln!("WARN: 温控目标已设置但 pdm target_fcc hook 未挂上 (fcc_hook=0)，");
                eprintln!("WARN: 电流执行器缺失，温度闭环不会生效，只剩 JEITA 粗保护");
                eprintln!("WARN: 查 dmesg 是否有 sig mismatch（OTA 后厂商代码变动）。");
            }
            0
        }
        "pdm_tune_boost" => {
            let v = int_or(val, 1);
            if v < 1 || v > 8 { eprintln!("FAIL: range 1-8"); return 1; }
            if loaded && !wr(&format!("{}/pdm_tune_boost", P), &v.to_string()) { eprintln!("FAIL"); return 1; }
            if let Err(e) = toml_set("pdm_tune_boost", &v.to_string()) { eprintln!("FAIL: {}", e); return 1; }
            println!("OK pdm_tune_boost={} (1=stock, 2-8=fast ramp)", v);
            0
        }
        "pdm_fcc_force" => {
            let v = int_or(val, 0);
            if v < 0 || v > 30000 { eprintln!("FAIL: range 0-30000"); return 1; }
            if loaded && !wr(&format!("{}/pdm_fcc_force", P), &v.to_string()) { eprintln!("FAIL"); return 1; }
            if let Err(e) = toml_set("pdm_fcc_force", &v.to_string()) { eprintln!("FAIL: {}", e); return 1; }
            println!("OK pdm_fcc_force={} (0=off, 17300=default tier, 22000=CCC max)", v);
            0
        }
        "force_fcc" => {
            let v = int_or(val, 0);
            if let Err(e) = validate_input("force_fcc", val) { eprintln!("FAIL: {}", e); return 1; }
            if loaded && !wr(&format!("{}/force_fcc", P), &v.to_string()) { eprintln!("FAIL"); return 1; }
            if let Err(e) = toml_set("force_fcc", &v.to_string()) { eprintln!("FAIL: {}", e); return 1; }
            println!("OK force_fcc={} (0=default tier 17300, 22000=CCC)", v);
            0
        }
        "fake_cycle" => {
            let v = int_or(val, -2);
            if v < -1 || v > 10000 { eprintln!("FAIL: out of range"); return 1; }
            if loaded && !wr(&format!("{}/fake_cycle", P), val) { eprintln!("FAIL"); return 1; }
            if let Err(e) = toml_set("fake", val) { eprintln!("FAIL: {}", e); return 1; }
            kick();
            println!("OK {}={}", key, val);
            0
        }
        "charge_control_limit" => {
            if !wr(&format!("{}/charge_control_limit", BAT), val) { eprintln!("FAIL"); return 1; }
            if let Err(e) = toml_set("charge_control_limit", val) { eprintln!("FAIL: {}", e); return 1; }
            kick();
            println!("OK {}={}", key, val);
            0
        }
        "sc_tuisoc" => {
            

            let node_val = val.parse::<i64>().map(|v| if v <= 0 { 80 } else { v }).unwrap_or(80);
            if !wr(&format!("{}/sc_tuisoc", CHG), &node_val.to_string()) { eprintln!("FAIL"); return 1; }
            if let Err(e) = toml_set("sc_tuisoc", val) { eprintln!("FAIL: {}", e); return 1; }
            println!("OK {}={} (node={})", key, val, node_val);
            0
        }
        "pps_auto" => {
            if let Err(e) = toml_set("pps_auto", val) { eprintln!("FAIL: {}", e); return 1; }
            println!("OK pps_auto={} (saved; service applies only while Charging)", val);
            0
        }
        _ => {
            eprintln!("unknown key: {}", key);
            1
        }
    }
}

fn try_cmd(prog: &str, arg: &str) -> Result<String, String> {
    support::command(&format!("/system/bin/{}", prog), &[arg], 15)
}

fn cmd_modload() -> i32 {
    let _life = match Lock::acquire(LIFE_LOCK, Duration::from_secs(5)) { Ok(l) => l, Err(e) => { eprintln!("lifecycle lock: {}", e); return 1; } };
    if stopped() { eprintln!("stop requested; use start to resume"); return 1; }
    if Path::new("/sys/module/chgctl").exists() {
        println!("already loaded");
        return 0;
    }
    match try_cmd("insmod", KO) {
        Ok(_) => { println!("loaded"); 0 }
        Err(e) => { eprintln!("insmod failed: {}", e); 1 }
    }
}

fn cmd_modunload() -> i32 {
    match stop_services(true) {
        Ok(()) => { println!("stopped and unloaded"); 0 },
        Err(e) => { eprintln!("stop/unload failed: {}", e); 1 }
    }
}
fn stopped() -> bool {
    support::stop_requested(STOP, "/proc/sys/kernel/random/boot_id")
}
fn service_pause(seconds: u64) -> Result<(), String> {
    for _ in 0..seconds * 10 {
        if stopped() { return Err("stop requested".into()); }
        sleep(Duration::from_millis(100));
    }
    if stopped() { Err("stop requested".into()) } else { Ok(()) }
}
fn stop_services(unload: bool) -> Result<(), String> {
    
    
    let _life = Lock::acquire(LIFE_LOCK, Duration::from_secs(5)).map_err(|e| e.to_string())?;
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").map_err(|e| e.to_string())?;
    support::atomic_write(STOP, boot.trim()).map_err(|e| e.to_string())?;
    let _supervisor = Lock::acquire("/data/adb/modules/chgctl/.supervisor.lock", Duration::from_secs(30)).map_err(|e| format!("supervisor did not stop: {}", e))?;
    let _guard = Lock::acquire("/data/adb/modules/chgctl/.guard.lock", Duration::from_secs(30)).map_err(|e| format!("guard did not stop: {}", e))?;
    let _state = Lock::acquire(STATE_LOCK, Duration::from_secs(5)).map_err(|e| e.to_string())?;
    if unload && Path::new("/sys/module/chgctl").exists() { try_cmd("rmmod", "chgctl")?; }
    if unload && Path::new("/sys/module/chgctl").exists() { return Err("rmmod returned but module still present".into()); }
    Ok(())
}
fn now_str() -> String {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs().to_string()).unwrap_or_else(|_| "?".into())
}

fn cmd_service() -> Result<(), String> {
    let life = Lock::acquire(LIFE_LOCK, Duration::from_secs(5)).map_err(|e| e.to_string())?;
    if stopped() { return Err("stop requested".into()); }
    let _instance = Lock::acquire("/data/adb/modules/chgctl/.guard.lock", Duration::ZERO).map_err(|e| format!("guard singleton: {}", e))?;
    drop(life);

    let bat_node = format!("{}/cycle_count", BAT);
    let mut waited = 0;
    while !Path::new(&bat_node).exists() && waited < 120 {
        service_pause(1)?;
        waited += 1;
    }
    if !Path::new(&bat_node).exists() {
        return Err("battery psy not ready".into());
    }

    let init_lock = Lock::acquire(STATE_LOCK, Duration::from_secs(5)).map_err(|e| e.to_string())?;
    let config = fs::read_to_string(CONF).map_err(|e| e.to_string())?;
    validate_config(&config)?;
    if !Path::new("/sys/module/chgctl").exists() {
        if let Err(e) = try_cmd("insmod", KO) {
            return Err(e);
        }
    }

    let cfg_f64 = |key: &str, default: f64| toml_get(&config, key).and_then(|v| v.parse::<f64>().ok()).unwrap_or(default);
    let cfg_i64 = |key: &str, default: i64| toml_get(&config, key).and_then(|v| v.parse::<i64>().ok()).unwrap_or(default);
    let cfg_bool = |key: &str, default: bool| toml_get(&config, key).map(|v| v == "true" || v == "1").unwrap_or(default);
    let failed = std::cell::Cell::new(false);
    let apply_i = |param: &str, v: i64| {
        if !wr(&format!("{}/{}", P, param), &v.to_string()) {
            failed.set(true);
            let _ = writeln!(std::io::stderr(), "  {} = {} FAIL", param, v);
        }
    };
    apply_i("temp_mode", 0);
    if failed.get() { return Err("cannot disable temperature mode before restore".into()); }
    apply_i("temp_floor", 0);
    if failed.get() { return Err("cannot clear floor before restoring bounds".into()); }
    apply_i("temp_cap", (cfg_f64("clamp_max", 42.0) * 10.0).round() as i64);
    apply_i("temp_floor", (cfg_f64("clamp_min", 0.0) * 10.0).round() as i64);
    apply_i("temp_fixed", (cfg_f64("fixed", 30.0) * 10.0).round() as i64);
    if failed.get() { return Err("temperature restore failed; mode left disabled".into()); }
    apply_i("temp_mode", cfg_i64("mode", 0));
    apply_i("charge_only", if cfg_bool("charge_only", false) { 1 } else { 0 });
    apply_i("fake_cycle", cfg_i64("fake", -1));
    apply_i("flatten_step", if cfg_bool("flatten", false) { 1 } else { 0 });
    apply_i("thermal_ignore", if cfg_bool("thermal_ignore", false) { 1 } else { 0 });
    apply_i("force_fcc", cfg_i64("force_fcc", 0));
    apply_i("pdm_taper_off", if cfg_bool("pdm_taper_off", false) { 1 } else { 0 });
    apply_i("verbose", if cfg_bool("verbose", false) { 1 } else { 0 });
    

    {
        let t0 = cfg_i64("pdm_fcc_target", 0);
        let f0 = cfg_i64("pdm_fcc_force", 0);
        apply_i("pdm_fcc_force", if t0 > 0 && f0 == 0 { 17300 } else { f0 });
    }
    apply_i("pdm_tune_boost", cfg_i64("pdm_tune_boost", 1));
    apply_i("pdm_fcc_target", cfg_i64("pdm_fcc_target", 0));
    apply_i("pdm_swcv_guard", if cfg_bool("pdm_swcv_guard", false) { 1 } else { 0 });
    apply_i("pdm_swcv_max", cfg_i64("pdm_swcv_max", 4450));
    apply_i("ov_w0", cfg_i64("ov_w0", 0));
    apply_i("ov_guard", if cfg_bool("ov_guard", false) { 1 } else { 0 });
    let sc = cfg_i64("sc_tuisoc", -1);
    if sc != -1 {
        if !wr(&format!("{}/sc_tuisoc", CHG), &sc.to_string()) {
            let _ = writeln!(std::io::stderr(), "  sc_tuisoc = {} FAIL (optional restore; continuing)", sc);
        }
    }
    let cl = cfg_i64("charge_control_limit", -1);
    if cl != -1 {
        if !wr(&format!("{}/charge_control_limit", BAT), &cl.to_string()) {
            let _ = writeln!(std::io::stderr(), "  charge_control_limit = {} FAIL (optional restore; continuing)", cl);
        }
    }

    kick();

    if let Ok(t) = fs::read_to_string(PROC) {
        

        let cfg_target = cfg_i64("pdm_fcc_target", 0);
        let hook = parse_proc_text(&t).fhook;
        if cfg_target > 0 && hook == "0" {
            let msg = format!("chgctl: WARN pdm_fcc_target={} set but fcc_hook=0 — thermal loop has NO current actuator, only JEITA coarse protection remains (bypassed too if temp fake is on)", cfg_target);
            let mut delivered = false;
            if let Ok(mut k) = fs::OpenOptions::new().write(true).open("/dev/kmsg") {
                delivered = writeln!(k, "{}", msg).is_ok();
            }
            if !delivered { eprintln!("{}", msg); }
        }
    }
    if failed.get() { return Err("one or more initial module parameters failed".into()); }
    drop(init_lock);

    

    let bl_path = "/sys/class/leds/lcd-backlight/brightness";
    
    let mut last_target: Option<i64> = None;
    loop {
        service_pause(8)?;
        
        if let Err(e) = support::pps_auto_tick(CONF, STATE_LOCK, &format!("{}/status", BAT), PDV) {
            let _ = writeln!(std::io::stderr(), "pps_auto: {}", e);
        }
        let cur = rd(&format!("{}/pdm_fcc_target", P)).parse::<i64>().unwrap_or(-1);
        if cur == 0 { last_target = None; }
        
        
        

        {
            
            let effective = last_target.map(|v| v.to_string()).unwrap_or_else(|| "unknown".into());
            if let Err(e) = support::atomic_write("/data/adb/modules/chgctl/guard.status", &format!("pid={} epoch={} current={} effective={} effective_kind=historical_last_applied\n", std::process::id(), now_str(), cur, effective)) { let _ = writeln!(std::io::stderr(), "heartbeat write failed: {}", e); }
        }
        if cur < 0 { let _ = writeln!(std::io::stderr(), "guard: target unavailable"); continue; }
        

        {
            let cfg_force = toml_get(&rd(CONF), "pdm_fcc_force").and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
            let force_cur = rd(&format!("{}/pdm_fcc_force", P)).parse::<i64>().unwrap_or(-1);
            let thermal_on = cur > 0;
            let want = if thermal_on && cfg_force == 0 { 17300 } else { cfg_force };
            if force_cur >= 0 && force_cur != want {
                if wr(&format!("{}/pdm_fcc_force", P), &want.to_string()) {
                    let _ = writeln!(std::io::stderr(), "  guard: fcc_force={} (thermal {})", want, if thermal_on { "on" } else { "off" });
                }
            }
        }
        if cur == 0 {
            continue;
        }
        let snapshot = match fs::read_to_string(CONF) { Ok(c) => c, Err(e) => { let _ = writeln!(std::io::stderr(), "guard config read: {}", e); continue; } };
        if let Err(e) = validate_config(&snapshot) { let _ = writeln!(std::io::stderr(), "guard config invalid: {}", e); continue; }
        let cfg = |key: &str, default: f64| toml_get(&snapshot, key).and_then(|v| v.parse::<f64>().ok()).unwrap_or(default);
        
        let bl: i64 = match rd(bl_path).parse() { Ok(v) => v, Err(_) => { let _ = writeln!(std::io::stderr(), "guard: brightness unavailable"); continue; } };
        let screen_on = bl > 0;
        

        let has_rules = snapshot.lines().any(|line| {
            let line = line.split('#').next().unwrap_or("").trim();
            match line.split_once('=') {
                Some((k, v)) if k.trim().starts_with("app.") => {
                    v.trim().parse::<f64>().map(|x| x > 0.0).unwrap_or(false)
                }
                _ => false,
            }
        });
        let t = if screen_on {
            let mut t = cfg("tgt_on", 45.0);
            if has_rules {
                let txt = match support::command("/system/bin/dumpsys", &["activity", "activities"], 3) {
                    Ok(txt) => txt,
                    Err(e) => { let _ = writeln!(std::io::stderr(), "guard foreground: {}; skipping cycle", e); continue; }
                };
                let pkg = match support::foreground_package(&txt) {
                    Ok(pkg) => pkg,
                    Err(e) => { let _ = writeln!(std::io::stderr(), "guard foreground: {}; skipping cycle", e); continue; }
                };
                t = rule_target(t, cfg(&format!("app.{}", pkg), f64::NAN));
            }
            t
        } else {
            cfg("tgt_off", 48.0)
        };
        let target = (t * 10.0).round() as i64;
        let _lock = match Lock::acquire(STATE_LOCK, Duration::from_secs(2)) { Ok(l) => l, Err(e) => { let _ = writeln!(std::io::stderr(), "guard lock: {}", e); continue; } };
        let config = match fs::read_to_string(CONF) { Ok(c) => c, Err(e) => { let _ = writeln!(std::io::stderr(), "guard config: {}", e); continue; } };
        if let Err(e) = validate_config(&config) { let _ = writeln!(std::io::stderr(), "guard config: {}", e); continue; }
        if config != snapshot { continue; }
        let cur = rd(&format!("{}/pdm_fcc_target", P)).parse::<i64>().unwrap_or(-1);
        if guard_write_needed(&config, cur, target) {
            if wr(&format!("{}/pdm_fcc_target", P), &target.to_string()) {
                last_target = Some(target);
                let _ = writeln!(std::io::stderr(), "  guard: target={} (screen {})", target, if screen_on { "on" } else { "off" });
            } else { let _ = writeln!(std::io::stderr(), "guard: write target={} failed", target); }
        } else if cur == target {
            last_target = Some(target);
        }

    }
}

fn supervise() -> Result<(), String> {
    let life = Lock::acquire(LIFE_LOCK, Duration::from_secs(5)).map_err(|e| e.to_string())?;
    if stopped() { return Err("stop requested; use start to resume".into()); }
    let _lock = Lock::acquire("/data/adb/modules/chgctl/.supervisor.lock", Duration::ZERO).map_err(|e| format!("supervisor singleton: {}", e))?;
    drop(life);
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut delay = 15u64;
    loop {
        if stopped() { return Ok(()); }
        
        match Lock::acquire("/data/adb/modules/chgctl/.guard.lock", Duration::ZERO) {
            Ok(lock) => drop(lock),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => { service_pause(60)?; continue; }
            Err(e) => return Err(format!("guard lock: {}", e)),
        }
        let started = std::time::Instant::now();
        let mut command = std::process::Command::new(&exe);
        command.arg("service");
        
        command.stderr(std::process::Stdio::null());
        let status = command.status();
        if started.elapsed() >= Duration::from_secs(300) { delay = 15; }
        let outcome = match status {
            Ok(s) => { use std::os::unix::process::ExitStatusExt; format!("exit_code={:?} signal={:?}", s.code(), s.signal()) },
            Err(e) => format!("spawn/wait error: {}", e),
        };
        let message = format!("supervisor {} child {} runtime={}s; retry={}s\n", now_str(), outcome, started.elapsed().as_secs(), delay);
        eprint!("{}", message);
        service_pause(delay)?;
        delay = (delay * 2).min(300);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
        Some("get") => { if let Err(e) = cmd_get() { eprintln!("get failed: {}", e); std::process::exit(1); } },
        Some("set") => {
            let key = args.get(2).map(|s| s.as_str()).unwrap_or("").to_string();
            let val = args[3.min(args.len())..].join(" ");
            let code = cmd_set(&key, &val);
            std::process::exit(code);
        }
        Some("modload") => { std::process::exit(cmd_modload()); }
        Some("modunload") => { std::process::exit(cmd_modunload()); }
        Some("stop") => { if let Err(e) = stop_services(false) { eprintln!("stop failed: {}", e); std::process::exit(1); } },
        Some("start") => {
            let result = (|| -> Result<(), String> {
                let _life = Lock::acquire(LIFE_LOCK, Duration::from_secs(5)).map_err(|e| e.to_string())?;
                match fs::remove_file(STOP) { Ok(()) => (), Err(e) if e.kind() == std::io::ErrorKind::NotFound => (), Err(e) => return Err(e.to_string()) }
                Ok(())
            })().and_then(|()| supervise());
            if let Err(e) = result { eprintln!("start failed: {}", e); std::process::exit(1); }
        },
        Some("svc") => {
            

            let key = args.get(2).map(|s| s.as_str()).unwrap_or("");
            let val = args.get(3).map(|s| s.as_str()).unwrap_or("");
            std::process::exit(cmd_set(key, val));
        }
        Some("supervise") => { if let Err(e) = supervise() { eprintln!("supervisor failed: {}", e); std::process::exit(1); } },
        Some("service") => { if let Err(e) = cmd_service() { eprintln!("service failed: {}", e); std::process::exit(1); } },
        _ => {
            eprintln!("usage: chgctl {{get|set <key> <val>|modload|modunload|start|stop|supervise|service}}");
            eprintln!("  set temp_cap 43.5   (°C)");
            eprintln!("  set temp_mode 0|1|2");
            eprintln!("  set charge_only 0|1");
            eprintln!("  set fake_cycle -1|N");
            eprintln!("  set flatten_step|pdm_taper|thermal_ignore 0|1");
            eprintln!("  set force_fcc 0|100-30000 (mA, 0=默认档 17300)");
            eprintln!("  set pdm_fcc_force 0-30000 (0=off, 17300=默认档, 22000=CCC 顶满)");
            eprintln!("  set pdm_tune_boost 1-8 (1=原厂软启动, 4=推荐加速)");
            std::process::exit(1);
        }
    }
}

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn force_fcc_matches_kernel_boundaries() {
        for v in ["0", "100", "30000"] {
            assert!(validate_input("force_fcc", v).is_ok(), "{v}");
            assert!(validate_config(&format!("force_fcc={v}")).is_ok(), "{v}");
        }
        for v in ["-1", "1", "99", "100.5", "30001"] {
            assert!(validate_input("force_fcc", v).is_err(), "{v}");
            assert!(validate_config(&format!("force_fcc={v}")).is_err(), "{v}");
        }
        for v in ["0", "1", "99", "100", "30000"] {
            assert!(validate_input("pdm_fcc_force", v).is_ok(), "{v}");
            assert!(validate_config(&format!("pdm_fcc_force={v}")).is_ok(), "{v}");
        }
    }
    #[test] fn removed_bypass_is_only_an_ignored_legacy_key() {
        for v in ["0", "1", "true", "false", "obsolete"] {
            assert!(validate_input("bypass", v).is_err());
            assert!(validate_config(&format!("bypass={}\npdm_fcc_target=450\n", v)).is_ok());
        }
        assert_eq!(cmd_set("bypass", "1"), 1);
        assert_eq!(cmd_set_locked("bypass", "1"), 1);
    }
    #[test] fn config_compatibility() { assert!(validate_config(include_str!("../../ksumodule/config.toml")).is_ok()); assert!(validate_config("pdm_fcc_target=450 # deci C\ntgt_on=45.0\ntgt_off=42.0\napp.example = 0\n").is_ok()); }
    #[test] fn guard_rechecks_disable_and_actual_value() {
        assert!(!guard_write_needed("pdm_fcc_target=0", 450, 420));
        assert!(!guard_write_needed("pdm_fcc_target=450", 0, 420));
        assert!(guard_write_needed("pdm_fcc_target=450", 500, 450));
        assert!(!guard_write_needed("pdm_fcc_target=450", 450, 450));
    }
    #[test] fn rules_with_inline_comments() {
        assert_eq!(app_rules_text("app.example=45.5 # rule\napp.deleted = 0 # removed\napp.example=50\n"), "example:45.5");
    }
    #[test] fn legacy_optional_and_boolean_values() {
        let legacy = "[temperature]\nmode=-1\ncharge_only=1 # legacy\nbat_tmp_th=55\ncharge_control_limit=-1\napp.example=0.0 # deleted\nunknown=retained\n";
        assert!(validate_config(legacy).is_ok());
        assert_eq!(toml_get(legacy, "bat_tmp_th").as_deref(), Some("55"));
        assert!(!config_edit("temp_mode", "1").0.contains("bat_tmp_th"));
        assert!(validate_config("").is_ok());
    }
    #[test] fn strict_input() { for (k,v) in [("pdm_swcv_max","oops"),("force_fcc","NaN"),("pdm_tune_boost","1.5"),("bypass","oops"),("app_temp","bad#pkg 45")] { assert!(validate_input(k,v).is_err(), "{} {}",k,v); } assert!(validate_config("tgt_on=inf").is_err()); }
    #[test] fn deleted_rule_falls_back() { assert_eq!(rule_target(45.,0.),45.); assert_eq!(rule_target(45., f64::NAN),45.); assert_eq!(rule_target(45.,50.),50.); }
    #[test] fn raw_target_units() { assert_eq!(support::value("pdm_fcc_target=450", "pdm_fcc_target").unwrap().parse::<i64>().unwrap(),450); }
}

#[cfg(test)] mod proc_contract_tests {
    use super::*;
    #[test] fn actual_proc_format_distinguishes_counters() {
        let p = parse_proc_text("stats:\n  temp_rewrites=12 cycle_rewrites=3 thermal_ignored=47 observed=9 taper_nulled=8 fcc_forced=2 tune_boosted=1\n  charger_state=1\n  info=0x123 captured=yes applied=1 saved=1\n  table=1,2,3\n  orig=4,5,6\nraw_temp bms=432 battery=310\nraw_cycle=178\nlast_out=420\n");
        assert_eq!((&*p.rw, &*p.crw, &*p.thermal_rw, &*p.tnul), ("12", "3", "47", "8"));
        assert_eq!((&*p.raw, &*p.rcyc, &*p.out, &*p.cstate), ("432", "178", "420", "1"));
        assert_eq!((&*p.stcap, &*p.stapp, &*p.sttbl, &*p.storg), ("yes", "1", "1,2,3", "4,5,6"));
    }
    #[test] fn missing_raw_cycle_is_not_fake_battery() {
        let p = parse_proc_text("stats:\n  temp_rewrites=9 cycle_rewrites=2 taper_nulled=0\n");
        assert_eq!(p.thermal_rw, "0");
        assert_eq!(reported_raw_cycle(true, &p.rcyc, "888"), "-");
        assert_eq!(reported_raw_cycle(false, &p.rcyc, "178"), "178");
        assert_eq!(reported_raw_cycle(true, "178", "888"), "178");
        assert_eq!(parse_proc_text("").raw, "-");
    }
    #[test] fn target_cli_boundaries() {
        for v in ["0", "0.0", "35", "35.01", "45.5", "55"] { assert!(validate_input("pdm_fcc_target", v).is_ok(), "{v}"); }
        for v in ["-1", "0.01", "30", "34.99", "55.01", "NaN", "inf", "oops"] { assert!(validate_input("pdm_fcc_target", v).is_err(), "{v}"); }
    }
    #[test] fn target_config_boundaries() {
        for v in ["0", "350", "351", "455", "550"] { assert!(validate_config(&format!("pdm_fcc_target={v}")).is_ok(), "{v}"); }
        for v in ["-1", "1", "300", "349", "551", "350.5", "350.0", "NaN", "inf"] { assert!(validate_config(&format!("pdm_fcc_target={v}")).is_err(), "{v}"); }
    }
}

#[cfg(test)] mod fcc_hook_contract_tests {
    use super::*;
    

    #[test] fn parses_fcc_hook_from_actual_policy_line() {
        let real = "policy:\n  temp_mode=0 temp_cap=320 temp_floor=0 temp_fixed=300 charge_only=0\n  charger_state=0\n  fake_cycle=5 flatten_step=1 force_fcc=22000 pdm_taper_off=1 thermal_ignore=1 verbose=0 pdm_fcc_force=22000 fcc_hook=1 pdm_tune_boost=6 fcc_eff=22000 fcc_target=450 swcv_guard=1 swcv_max=4500\n";
        assert_eq!(&*parse_proc_text(real).fhook, "1");
        assert_eq!(&*parse_proc_text("  fake_cycle=5 fcc_hook=0 fcc_target=450\n").fhook, "0");
        assert_eq!(&*parse_proc_text("policy:\n  fake_cycle=5\n").fhook, "-1");
        assert_eq!(&*parse_proc_text("").fhook, "-1");
    }
    

    #[test] fn parses_ov_hook_without_shadowing() {
        let real = "policy:\n  fake_cycle=5 force_fcc=22000 pdm_fcc_force=17300 fcc_hook=1 pdm_tune_boost=8 fcc_eff=0 fcc_target=0 swcv_guard=1 swcv_max=4500 ov_guard=1 ov_w0=4560 ov_hook=1\nstats:\n  taper_nulled=488 ov_rewrites=1084\n";
        let p = parse_proc_text(real);
        assert_eq!(&*p.ovh, "1");
        assert_eq!(&*p.ovn, "1084");
        assert_eq!(&*p.fhook, "1");
        
        assert_eq!(&*parse_proc_text("stats:\n  ov_rewrites=5\n").ovh, "-1");
    }
}

#[cfg(test)] mod set_recovery_tests {
    use super::*;
    #[test] fn validates_candidate_not_original() {
        assert!(preflight_set(Ok("force_fcc=50\n"), "force_fcc", "100").is_ok());
        assert!(preflight_set(Ok("mode=9\n"), "temp_mode", "1").is_ok());
        assert!(preflight_set(Ok("pdm_fcc_target=1\n"), "pdm_fcc_target", "45.5").is_ok());
        assert!(preflight_set(Ok("app.com.example=99\n"), "app_temp", "com.example 40").is_ok());
        assert!(preflight_set(Ok("force_fcc=50\n"), "temp_mode", "1").is_err());
    }
    #[test] fn only_explicit_closing_bypasses_bad_or_unreadable_config() {
        for (key, val) in [("temp_mode","0"),("pdm_fcc_target","0.0"),("pdm_fcc_force","0"),("flatten_step","false"),("fake_cycle","-1"),("pdm_tune_boost","1")] {
            assert!(preflight_set(Ok("force_fcc=50\n"), key, val).is_ok());
            assert!(preflight_set(Err("unreadable"), key, val).is_ok());
        }
        for (key, val) in [("force_fcc","0"),("charge_only","0"),("temp_mode","1"),("pdm_fcc_target","45"),("pdm_fcc_target","NaN")] {
            assert!(preflight_set(Err("unreadable"), key, val).is_err());
            assert!(preflight_set(Ok("tgt_on=99\n"), key, val).is_err());
        }
    }
    #[test] fn persistence_preserves_unrelated_invalid_fields_and_reports_error() {
        let dir = std::env::temp_dir().join(format!("chgctl-recovery-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let path = path.to_str().unwrap();
        fs::write(path, "# keep\nforce_fcc=50 # legacy\npdm_fcc_target=450\nunknown=retained\n").unwrap();
        let err = save_config_at(path, "pdm_fcc_target", "0").unwrap_err();
        assert!(err.contains("requested setting saved"));
        assert_eq!(fs::read_to_string(path).unwrap(), "# keep\nforce_fcc=50 # legacy\npdm_fcc_target = 0\nunknown=retained\n");
        save_config_at(path, "force_fcc", "100").unwrap();
        fs::write(path, [0xff, 0xfe]).unwrap();
        assert!(save_config_at(path, "mode", "0").unwrap_err().contains("config not overwritten"));
        assert_eq!(fs::read(path).unwrap(), [0xff, 0xfe]);
        fs::remove_file(path).unwrap();
        assert!(save_config_at(path, "mode", "0").is_err());
        assert!(!Path::new(path).exists());
        fs::remove_dir(dir).unwrap();
    }
    #[test] fn known_foreground_without_rule_uses_default() {
        let pkg = support::foreground_package("topResumedActivity=ActivityRecord{x u999 com.example/.Main t1}").unwrap();
        let text = "tgt_on=45\napp.com.other=38\n";
        let rule = toml_get(text, &format!("app.{}",pkg)).and_then(|v| v.parse().ok()).unwrap_or(f64::NAN);
        assert_eq!(rule_target(45., rule), 45.);
    }
}

#[cfg(test)] mod review_tests {
    use super::*;
    #[test] fn cap_floor_contract_and_candidate_repair() {
        for (cap, floor) in [(0,1000),(1000,0),(1000,1000),(420,420)] { assert!(validate_bounds(cap,floor).is_ok()); }
        for (cap, floor) in [(-1,0),(1001,0),(420,421),(0,-1)] { assert!(validate_bounds(cap,floor).is_err()); }
        assert!(validate_config("clamp_max=42\nclamp_min=43").is_err());
        assert!(validate_config("clamp_max=0\nclamp_min=90").is_ok());
        assert!(preflight_set(Ok("clamp_max=42\nclamp_min=43"), "temp_cap", "44").is_ok());
        assert!(preflight_set(Ok("clamp_max=42\nclamp_min=40"), "temp_cap", "39").is_err());
        assert!(validate_input("temp_fixed", "-20").is_ok());
        assert!(validate_input("temp_cap", "-0.1").is_err());
        assert!(validate_input("temp_cap", "90").is_ok());
    }
    #[test] fn legacy_pd_record_is_ignored() {
        assert!(validate_config("pd_verifed=obsolete").is_ok());
    }
}

#[cfg(test)] mod pps_contract_tests {
    use super::*;
    #[test] fn pps_configuration_and_removed_raw_cli() {
        for v in ["true", "false"] {
            assert!(validate_input("pps_auto", v).is_ok());
            assert!(validate_config(&format!("pps_auto={v}")).is_ok());
        }
        for v in ["1", "0", "oops"] { assert!(validate_config(&format!("pps_auto={v}")).is_err()); }
        for v in ["0", "1"] { assert!(validate_input("usbpd_verifed", v).is_err()); }
        assert!(validate_config("pd_verifed=obsolete").is_ok());
        assert!(preflight_set(Ok("force_fcc=50"), "pps_auto", "false").is_ok());
    }
    #[test] fn pps_tick_precedes_temperature_early_exit() {
        let source = include_str!("main.rs");
        let service_loop = source.split("        service_pause(8)?;").nth(1).unwrap();
        assert!(service_loop.find("support::pps_auto_tick(").unwrap() < service_loop.find("continue;").unwrap());
    }
}
