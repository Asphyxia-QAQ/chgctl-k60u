use std::{fs::{self, File, OpenOptions}, io::{self, Write}, os::fd::AsRawFd, path::Path, process::{Command, Stdio}, thread::sleep, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};
extern "C" { fn flock(fd: i32, operation: i32) -> i32; }

pub fn heartbeat_age(status_path: &str) -> Option<u64> {
    let txt = fs::read_to_string(status_path).ok()?;
    for kv in txt.split_whitespace() {
        if let Some(epoch) = kv.strip_prefix("epoch=") {
            let e: u64 = epoch.parse().ok()?;
            let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
            return Some(now.saturating_sub(e));
        }
    }
    None
}
pub struct Lock(File);
impl Lock {
    pub fn acquire(path: &str, timeout: Duration) -> io::Result<Self> {
        let f = OpenOptions::new().create(true).read(true).write(true).open(path)?;
        let start = Instant::now();
        loop {
            if unsafe { flock(f.as_raw_fd(), 2 | 4) } == 0 { return Ok(Self(f)); }
            let e = io::Error::last_os_error();
            if e.raw_os_error() != Some(11) { return Err(e); }
            if start.elapsed() >= timeout { return Err(io::Error::new(io::ErrorKind::WouldBlock, "lock busy")); }
            sleep(Duration::from_millis(20));
        }
    }
}
impl Drop for Lock { fn drop(&mut self) { unsafe { flock(self.0.as_raw_fd(), 8); } } }
pub fn value(text: &str, key: &str) -> Option<String> {
    text.lines().filter_map(|l| {
        let l = l.split('#').next()?.trim();
        let (k, v) = l.split_once('=')?;
        (k.trim() == key).then(|| v.trim().to_owned())
    }).next()
}
pub fn update(text: &str, key: &str, val: &str) -> String {
    let mut found = false;
    let mut lines = Vec::new();
    for l in text.lines() {
        if l.split_once('=').is_some_and(|(k, _)| k.trim() == key) {
            if !found {
                let comment = l.split_once('#').map(|(_, c)| format!(" #{}", c)).unwrap_or_default();
                lines.push(format!("{} = {}{}", key, val, comment));
                found = true;
            }
        } else { lines.push(l.to_owned()); }
    }
    if !found {
        let line = format!("{} = {}", key, val);
        match app_insert_pos(&lines, key) {
            Some(pos) => lines.insert(pos, line),
            None => lines.push(line),
        }
    }
    format!("{}\n", lines.join("\n"))
}

fn app_insert_pos(lines: &[String], key: &str) -> Option<usize> {
    if !key.starts_with("app.") { return None; }
    let header = lines.iter().position(|l| l.trim() == "[app_temps]")?;
    let mut last_app = None;
    for (i, l) in lines.iter().enumerate().skip(header + 1) {
        if l.trim_start().starts_with('[') { break; }
        if l.trim_start().starts_with("app.") { last_app = Some(i); }
    }
    Some(last_app.map_or(header + 1, |i| i + 1))
}
pub fn atomic_write(path: &str, text: &str) -> io::Result<()> {
    let tmp = format!("{}.tmp.{}.{}", path, std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    let result = (|| {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        if let Ok(md) = fs::metadata(path) { fs::set_permissions(&tmp, md.permissions())?; }
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        fs::rename(&tmp, path)?;
        
        let _ = File::open(Path::new(path).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."))).and_then(|d| d.sync_all());
        Ok(())
    })();
    if result.is_err() { let _ = fs::remove_file(&tmp); }
    result
}
pub fn json(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() { match c {
        '"' => out.push_str("\\\""), '\\' => out.push_str("\\\\"),
        c if c <= '\u{1f}' => out.push_str(&format!("\\u{:04x}", c as u32)),
        c => out.push(c),
    }}
    out.push('"'); out
}
pub fn command(prog: &str, args: &[&str], seconds: u64) -> Result<String, String> {
    command_in(prog, args, seconds, "/data/adb/modules/chgctl")
}
fn command_in(prog: &str, args: &[&str], seconds: u64, directory: &str) -> Result<String, String> {
    static NEXT_OUTPUT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let path = format!("{}/.cmd.{}.{}", directory, std::process::id(), NEXT_OUTPUT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let f = OpenOptions::new().create_new(true).read(true).write(true).open(&path).map_err(|e| e.to_string())?;
    fs::remove_file(&path).map_err(|e| e.to_string())?;
    let mut reader = f.try_clone().map_err(|e| e.to_string())?;
    let result = (|| {
        let mut child = Command::new(prog).args(args).stdout(Stdio::from(f.try_clone().map_err(|e| e.to_string())?)).stderr(Stdio::from(f)).spawn().map_err(|e| e.to_string())?;
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(s)) => { use std::io::{Read, Seek}; reader.rewind().map_err(|e| e.to_string())?; let mut text = String::new(); Read::by_ref(&mut reader).take(4 * 1024 * 1024).read_to_string(&mut text).map_err(|e| e.to_string())?; return if s.success() { Ok(text) } else { Err(format!("{}: {}", s, text.chars().take(500).collect::<String>())) }; }
                Ok(None) if start.elapsed() < Duration::from_secs(seconds) => sleep(Duration::from_millis(50)),
                other => { let _ = child.kill(); let _ = child.wait(); return Err(format!("command timeout/wait failure: {:?}", other)); }
            }
        }
    })();
    result
}
pub fn foreground_package(text: &str) -> Result<String, String> {
    let mut display = None;
    let mut has_displays = false;
    let mut primary = Vec::new();
    let mut unscoped = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Display #") {
            has_displays = true;
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            display = digits.parse::<u32>().ok();
            continue;
        }
        if line.starts_with("topResumedActivity=") || line.starts_with("topResumedActivity:") {
            if display == Some(0) { primary.push(line); }
            else if display.is_none() { unscoped.push(line); }
        }
    }
    let lines = if has_displays { primary } else { unscoped };
    if lines.len() != 1 { return Err("foreground missing or ambiguous on display 0".into()); }
    let words: Vec<_> = lines[0].split_whitespace().collect();
    let mut packages = Vec::new();
    for pair in words.windows(2) {
        if pair[0].strip_prefix('u').is_some_and(|u| !u.is_empty() && u.bytes().all(|b| b.is_ascii_digit())) {
            if let Some((pkg, activity)) = pair[1].split_once('/') {
                if !pkg.is_empty() && !activity.is_empty() && pkg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_') {
                    packages.push(pkg);
                }
            }
        }
    }
    if packages.len() == 1 { Ok(packages[0].to_owned()) } else { Err("foreground record is malformed".into()) }
}

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn concurrent_command_outputs_are_independent() {
        let threads: Vec<_> = (0..8).map(|i| std::thread::spawn(move || {
            let expected = format!("worker-{}", i);
            let output = command_in("/bin/echo", &[&expected], 2, concat!(env!("CARGO_MANIFEST_DIR"), "/target")).unwrap();
            assert_eq!(output.trim(), expected);
        })).collect();
        for thread in threads { thread.join().unwrap(); }
    }
    #[test] fn timeout_and_exit() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/target");
        assert_eq!(command_in("/bin/echo", &["hello"], 2, dir).unwrap(), "hello\n");
        assert!(command_in("/bin/false", &[], 2, dir).is_err());
        let t = Instant::now(); assert!(command_in("/bin/sleep", &["5"], 0, dir).is_err()); assert!(t.elapsed() < Duration::from_secs(2));
    }
    #[test] fn legacy_config() { let s="[a]\npdm_fcc_target=450 # deci C\napp.foo = 0\n"; assert_eq!(value(s,"pdm_fcc_target").unwrap(),"450"); let s=update(s,"pdm_fcc_target","420"); assert_eq!(value(&s,"pdm_fcc_target").unwrap(),"420"); assert!(s.contains("# deci C")); }
    #[test] fn escape() { assert_eq!(json("a\"\\\n"), "\"a\\\"\\\\\\u000a\""); }
    #[test] fn app_rule_inserts_into_section() { let s="[app_temps]\napp.a.x = 40\n# note\nother = 1\n[advanced]\nverbose = false\n"; let u=update(s,"app.b.y","43"); let lines:Vec<&str>=u.lines().collect(); let ia=lines.iter().position(|l| l.starts_with("app.a.x")).unwrap(); let ib=lines.iter().position(|l| l.starts_with("app.b.y")).unwrap(); let ino=lines.iter().position(|l| *l=="# note").unwrap(); let iad=lines.iter().position(|l| *l=="[advanced]").unwrap(); assert!(ia < ib && ib < ino && ino < iad); }
    #[test] fn app_rule_inserts_after_header_when_no_rules() { let s="[app_temps]\n# comment\nother = 1\n"; let u=update(s,"app.c.z","45"); let lines:Vec<&str>=u.lines().collect(); let ih=lines.iter().position(|l| *l=="[app_temps]").unwrap(); let ic=lines.iter().position(|l| l.starts_with("app.c.z")).unwrap(); let io=lines.iter().position(|l| *l=="other = 1").unwrap(); assert!(ih < ic && ic < io); }
    #[test] fn app_rule_without_section_still_appends() { let u=update("mode = 0\n","app.x","45"); assert!(u.lines().last().unwrap().starts_with("app.x")); }
    #[test] fn duplicate_cleanup() { assert_eq!(update("x=1\nx = 2\n","x","3"),"x = 3\n"); }
    #[test] fn atomic_and_lock() { let p=format!("{}/chgctl-test-{}",concat!(env!("CARGO_MANIFEST_DIR"), "/target"),std::process::id()); let lock=format!("{}.lock",p); let a=Lock::acquire(&lock,Duration::ZERO).unwrap(); assert!(Lock::acquire(&lock,Duration::ZERO).is_err()); drop(a); let _b=Lock::acquire(&lock,Duration::ZERO).unwrap(); atomic_write(&p,"old").unwrap(); atomic_write(&p,"new").unwrap(); assert_eq!(fs::read_to_string(&p).unwrap(),"new"); fs::remove_file(p).unwrap(); fs::remove_file(lock).unwrap(); }
}

#[cfg(test)] mod foreground_tests {
    use super::foreground_package;
    #[test] fn selects_primary_display_and_accepts_users() {
        let dump = "Display #2 (activities):\n topResumedActivity=ActivityRecord{x u0 com.virtual/.Main t2}\nDisplay #0 (activities):\n topResumedActivity=ActivityRecord{x u999 com.primary/.Main t1}\n";
        assert_eq!(foreground_package(dump).unwrap(), "com.primary");
        assert_eq!(foreground_package("topResumedActivity=ActivityRecord{x u10 com.work/.Main t1}").unwrap(), "com.work");
    }
    #[test] fn refuses_missing_null_ambiguous_or_malformed_foreground() {
        for dump in ["", "permission denied", "topResumedActivity=null", "topResumedActivity=ActivityRecord{x ux com.bad/.Main}", "Display #1 (activities):\n topResumedActivity=ActivityRecord{x u0 com.virtual/.Main}", "Display #0 (activities):\n topResumedActivity=null\nDisplay #2 (activities):\n topResumedActivity=ActivityRecord{x u0 com.virtual/.Main}", "topResumedActivity=ActivityRecord{x u0 com.one/.Main}\ntopResumedActivity=ActivityRecord{x u0 com.two/.Main}"] {
            assert!(foreground_package(dump).is_err(), "{dump}");
        }
    }
}

pub fn stop_requested(marker: &str, boot_path: &str) -> bool {
    let boot = match fs::read_to_string(boot_path) { Ok(b) if !b.trim().is_empty() => b, _ => return true };
    match fs::read_to_string(marker) {
        Ok(value) => value.trim() == boot.trim(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(_) => true,
    }
}
#[cfg(test)] mod lifecycle_tests {
    use super::*;
    #[test] fn cooperative_stop_releases_identity_lock_without_pid_signals() {
        let dir = std::env::temp_dir().join(format!("chgctl-lifecycle-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let boot = dir.join("boot").to_str().unwrap().to_owned();
        let marker = dir.join("stop").to_str().unwrap().to_owned();
        let lock = dir.join("guard.lock").to_str().unwrap().to_owned();
        fs::write(&boot, "boot-a").unwrap();
        assert!(!stop_requested(&marker, &boot));
        fs::write(&marker, "boot-old").unwrap();
        assert!(!stop_requested(&marker, &boot));
        let (tx, rx) = std::sync::mpsc::channel();
        let (b,m,l) = (boot.clone(),marker.clone(),lock.clone());
        let worker = std::thread::spawn(move || {
            let _identity = Lock::acquire(&l, Duration::ZERO).unwrap();
            tx.send(()).unwrap();
            let timeout = Instant::now();
            while !stop_requested(&m,&b) { assert!(timeout.elapsed() < Duration::from_secs(2)); sleep(Duration::from_millis(10)); }
        });
        rx.recv().unwrap();
        assert!(Lock::acquire(&lock, Duration::ZERO).is_err());
        atomic_write(&marker, "boot-a").unwrap();
        let stopped = Lock::acquire(&lock, Duration::from_secs(2)).unwrap();
        worker.join().unwrap();
        assert!(stop_requested(&marker, &boot));
        fs::write(&boot, "boot-b").unwrap();
        assert!(!stop_requested(&marker, &boot));
        fs::remove_file(&boot).unwrap();
        assert!(stop_requested(&marker, &boot));
        drop(stopped);
        fs::remove_dir_all(dir).unwrap();
    }
}

pub fn pps_auto_tick(config: &str, lock: &str, status: &str, node: &str) -> io::Result<bool> {
    pps_auto_tick_with_writer(config, lock, status, node, |path| {
        
        OpenOptions::new().write(true).truncate(true).open(path)?.write_all(b"1\n")
    })
}
fn pps_auto_tick_with_writer<F>(config: &str, lock: &str, status: &str, node: &str, write_one: F) -> io::Result<bool>
where F: FnOnce(&str) -> io::Result<()> {
    let _state = Lock::acquire(lock, Duration::from_secs(5))?;
    let config = fs::read_to_string(config)?;
    if value(&config, "pps_auto").as_deref() != Some("true") { return Ok(false); }
    if fs::read_to_string(status)?.trim() != "Charging" { return Ok(false); }
    if fs::read_to_string(node)?.trim() != "0" { return Ok(false); }
    write_one(node)?;
    Ok(true)
}

#[cfg(test)] mod pps_tests {
    use super::*;
    #[test] fn production_tick_gates_and_reports_writes() {
        let dir = std::env::temp_dir().join(format!("chgctl-pps-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let paths: Vec<String> = ["config", "lock", "status", "node"].iter().map(|p| dir.join(p).to_str().unwrap().to_owned()).collect();
        let (config, lock, status, node) = (&paths[0], &paths[1], &paths[2], &paths[3]);
        for cfg in ["", "pps_auto=false", "pps_auto=invalid", "pd_verifed=1"] {
            fs::write(config, cfg).unwrap();
            
            assert!(!pps_auto_tick(config, lock, status, node).unwrap());
        }
        fs::write(config, "pps_auto=true\npdm_fcc_target=0\n").unwrap();
        for state in ["Discharging", "Full", "Unknown", "-", "", "charging", "Not charging"] {
            fs::write(status, state).unwrap();
            assert!(!pps_auto_tick(config, lock, status, node).unwrap());
        }
        fs::remove_file(status).unwrap();
        assert!(pps_auto_tick(config, lock, status, node).is_err());
        fs::write(status, "Charging\n").unwrap();
        assert!(pps_auto_tick(config, lock, status, node).is_err());
        for raw in ["1", "unknown", "", "00", "2", "-1"] {
            fs::write(node, raw).unwrap();
            assert!(!pps_auto_tick_with_writer(config, lock, status, node, |_| panic!("unexpected node write")).unwrap());
            assert_eq!(fs::read_to_string(node).unwrap(), raw);
        }
        fs::write(node, "0\n").unwrap();
        assert!(pps_auto_tick_with_writer(config, lock, status, node, |_| Err(io::Error::new(io::ErrorKind::PermissionDenied, "injected write failure"))).is_err());
        assert_eq!(fs::read_to_string(node).unwrap(), "0\n");
        
        assert!(pps_auto_tick(config, lock, status, node).unwrap());
        assert_eq!(fs::read_to_string(node).unwrap(), "1\n");
        assert!(!pps_auto_tick_with_writer(config, lock, status, node, |_| panic!("already one")).unwrap());

        
        for disable in [true, false] {
            fs::write(config, "pps_auto=true").unwrap();
            fs::write(status, "Charging").unwrap();
            fs::write(node, "0").unwrap();
            let held = Lock::acquire(lock, Duration::ZERO).unwrap();
            let p = paths.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            let worker = std::thread::spawn(move || {
                tx.send(()).unwrap();
                pps_auto_tick(&p[0], &p[1], &p[2], &p[3])
            });
            rx.recv().unwrap();
            if disable { atomic_write(config, "pps_auto=false").unwrap(); }
            else { fs::write(status, "Full").unwrap(); }
            drop(held);
            assert!(!worker.join().unwrap().unwrap());
            assert_eq!(fs::read_to_string(node).unwrap(), "0");
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
