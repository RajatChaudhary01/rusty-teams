mod version {
    pub fn build_version() -> &'static str {
        "experiment"
    }
}
#[path = "gen.rs"]
mod gen_dumps;
use gen_dumps::windows_impl as new;
use std::ffi::c_void;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Diagnostics::Debug::*;
use windows::Win32::System::Threading::*;
use windows::core::BOOL;

unsafe extern "system" fn slow(
    _: *mut c_void,
    _: *const MINIDUMP_CALLBACK_INPUT,
    _: *mut MINIDUMP_CALLBACK_OUTPUT,
) -> BOOL {
    unsafe { Sleep(new::slow_ms()) };
    BOOL(1)
}

fn old_dump(dir: &Path) -> bool {
    let file = std::fs::File::create(dir.join("old.dmp")).unwrap();
    let callback = MINIDUMP_CALLBACK_INFORMATION {
        CallbackRoutine: Some(slow),
        CallbackParam: std::ptr::null_mut(),
    };
    unsafe {
        MiniDumpWriteDump(
            GetCurrentProcess(),
            GetCurrentProcessId(),
            HANDLE(file.as_raw_handle()),
            new::DUMP_TYPE,
            None,
            None,
            Some(&callback),
        )
    }
    .is_ok()
}

fn gap(run: impl FnOnce()) -> (Duration, Duration) {
    let stop = Arc::new(AtomicBool::new(false));
    let worst = Arc::new(AtomicU64::new(0));
    let ticker = {
        let (stop, worst) = (stop.clone(), worst.clone());
        std::thread::spawn(move || {
            let mut last = Instant::now();
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
                let now = Instant::now();
                worst.fetch_max((now - last).as_micros() as u64, Ordering::Relaxed);
                last = now;
            }
        })
    };
    std::thread::sleep(Duration::from_millis(200));
    worst.store(0, Ordering::Relaxed);
    let started = Instant::now();
    run();
    let took = started.elapsed();
    std::thread::sleep(Duration::from_millis(50));
    stop.store(true, Ordering::Relaxed);
    ticker.join().unwrap();
    (took, Duration::from_micros(worst.load(Ordering::Relaxed)))
}

fn handles() -> u32 {
    let mut count = 0;
    unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) }.unwrap();
    count
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap();
    let dir = PathBuf::from(args.next().unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    for _ in 0..50 {
        std::thread::spawn(|| std::thread::park());
    }
    let ballast = vec![7u8; 400 << 20];
    std::hint::black_box(&ballast);
    let log = dir.join("crash.log");
    match mode.as_str() {
        "gap" => {
            let (took, still) = gap(|| assert!(old_dump(&dir)));
            println!("old: dump {took:?}, other threads stood still {still:?}");
            let mut name = String::new();
            let (took, still) = gap(|| name = new::write_hang_dump(&dir).unwrap());
            println!("new: dump {took:?}, other threads stood still {still:?}");
            let size = |n: &str| std::fs::metadata(dir.join(n)).unwrap().len();
            println!("sizes: old {} new {}", size("old.dmp"), size(&name));
        }
        "leak" => {
            new::write_hang_dump(&dir).unwrap();
            let before = handles();
            for _ in 0..50 {
                new::write_hang_dump(&dir).unwrap();
            }
            println!("handles before {before} after 50 dumps {}", handles());
        }
        "hang" => {
            new::install(dir.join("dumps"), log.clone());
            new::heartbeat();
            std::thread::sleep(Duration::from_secs(20));
            unsafe { std::ptr::null_mut::<u32>().write_volatile(1) };
        }
        "crash" | "quit" => {
            new::install(dir.join("dumps"), log);
            new::heartbeat();
            while std::fs::read_dir(dir.join("dumps")).unwrap().next().is_none() {
                std::thread::sleep(Duration::from_millis(20));
            }
            if mode == "crash" {
                unsafe { std::ptr::null_mut::<u32>().write_volatile(1) };
            }
            std::process::exit(0);
        }
        _ => unreachable!(),
    }
}
