// SPDX-License-Identifier: GPL-3.0-or-later
//! `tiny-mod-trigger` — on-demand kernel module activation by program or
//! hardware class.
//!
//! Every load goes through `modprobe-ta`, and `/etc/tinyalpine/module-exclusions.conf`
//! is checked *before* any load: an excluded module aborts with exit code 3 and
//! no `modprobe` is run. Modules that are not present in the module tree are
//! reported (never faked). A clean boot loads nothing for audio, Docker,
//! Bluetooth, cameras, CIFS or NFS.
//!
//! Subcommands:
//!   `tiny-mod-trigger trigger <program|class> [--unload] [--dry-run]`
//!   `tiny-mod-trigger plan <class>`
//!   `tiny-mod-trigger list`
//!
//! Exit codes: `0` success, `1` runtime error, `2` bad usage, `3` excluded or
//! unavailable (no hardware / module not in the bundle).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "../module/mod.rs"]
mod module;

use module::{Class, PlanError};

const EXIT_OK: i32 = 0;
const EXIT_ERROR: i32 = 1;
const EXIT_USAGE: i32 = 2;
const EXIT_UNAVAILABLE: i32 = 3;

const MODPROBE_TA: &str = "modprobe-ta";

fn root_dir() -> PathBuf {
    env::var_os("TINY_MOD_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// Map a program name to the module class it needs. `None` means the program
/// does not need on-demand modules.
pub fn class_for_program(program: &str) -> Option<Class> {
    Class::for_program(program)
}

/// Does the binary link `lib` (e.g. `libasound.so`)? Kept as a thin wrapper
/// around the shared helper so the trigger tests exercise the real probe.
pub fn binary_needs_library(path: &Path, library: &str) -> bool {
    module::binary_needs_library(path, library)
}

/// Audio hardware classes found in sysfs (PCI multimedia 0x0403 / modalias
/// `bc04sc03` and USB audio interface class 01 / `ic01`), returned as the
/// driver names to load.
pub fn audio_driver_modules(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let pci = root.join("sys/bus/pci/devices");
    if let Ok(entries) = fs::read_dir(&pci) {
        for entry in entries.flatten() {
            let class = fs::read_to_string(entry.path().join("class"))
                .unwrap_or_default()
                .trim()
                .to_string();
            let modalias = fs::read_to_string(entry.path().join("modalias"))
                .unwrap_or_default();
            // PCI base class/subclass 0x0403 is "multimedia audio"; the same
            // device appears in its modalias as bc04sc03.
            if class.starts_with("0x0403") || modalias.contains("bc04sc03") {
                out.push("snd_hda_intel".to_string());
            }
        }
    }
    let usb = root.join("sys/bus/usb/devices");
    if let Ok(entries) = fs::read_dir(&usb) {
        for entry in entries.flatten() {
            let class = fs::read_to_string(entry.path().join("bInterfaceClass"))
                .unwrap_or_default();
            let modalias = fs::read_to_string(entry.path().join("modalias"))
                .unwrap_or_default();
            if class.trim() == "01" || modalias.contains("ic01") {
                out.push("snd_usb_audio".to_string());
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Program or class -> module class, including binaries linked to
/// `libasound.so` whose name is not one of the well-known audio tools.
pub fn class_for_target(target: &str) -> Option<Class> {
    Class::parse(target).or_else(|| module::class_for_program_file(target))
}

/// Modules for `class`, including the hardware-specific drivers for audio.
pub fn modules_for_class(class: Class, root: &Path) -> Vec<String> {
    let mut modules: Vec<String> = module::class_modules(class)
        .iter()
        .map(|name| name.to_string())
        .collect();
    if class == Class::Audio {
        modules.extend(audio_driver_modules(root));
    }
    if class == Class::Docker {
        // OverlayFS is builtin in the TinyAlpine kernel; request it only when
        // the tree actually ships it as a module.
        modules.push("overlay".to_string());
    }
    modules
}

fn loaded_modules() -> Vec<String> {
    let text = fs::read_to_string("/proc/modules").unwrap_or_default();
    module::loaded_modules(&text)
}

fn run_modprobe(argv: &[String], dry_run: bool) -> i32 {
    println!("$ {}", argv.join(" "));
    if dry_run {
        return EXIT_OK;
    }
    match Command::new(&argv[0]).args(&argv[1..]).status() {
        Ok(status) => status.code().unwrap_or(EXIT_ERROR),
        Err(error) => {
            eprintln!("tiny-mod-trigger: {}: {error}", argv[0]);
            EXIT_ERROR
        }
    }
}

fn trigger(class: Class, unload: bool, dry_run: bool) -> i32 {
    let root = root_dir();
    let exclusions = module::load_exclusions(&root);
    let modules = modules_for_class(class, &root);
    let loaded = loaded_modules();
    let plan = match module::plan(&modules, &root, &loaded, &exclusions) {
        Ok(plan) => plan,
        Err(PlanError::Excluded(name)) => {
            eprintln!(
                "tiny-mod-trigger: {name} excluido en /etc/tinyalpine/module-exclusions.conf; \
                 no se carga nada"
            );
            return EXIT_UNAVAILABLE;
        }
    };
    for name in &plan.missing {
        eprintln!("tiny-mod-trigger: {name} no está en all-modules.sqfs (se omite)");
    }
    if !plan.already.is_empty() {
        println!("ya cargados: {}", plan.already.join(" "));
    }
    if unload {
        // Two passes: releasing dependents first lets the next pass unload the
        // modules that were still in use during the first one. The exit code
        // reflects the final state, not the intermediate failures.
        for _ in 0..2 {
            let candidates = module::unload_candidates(
                class,
                &module::loaded_modules(
                    &fs::read_to_string("/proc/modules").unwrap_or_default(),
                ),
            );
            if candidates.is_empty() {
                break;
            }
            for name in candidates {
                let _ = run_modprobe(&module::unload_argv(&name), dry_run);
            }
        }
        let remaining = module::unload_candidates(
            class,
            &module::loaded_modules(&fs::read_to_string("/proc/modules").unwrap_or_default()),
        );
        if remaining.is_empty() {
            return EXIT_OK;
        }
        eprintln!("tiny-mod-trigger: siguen cargados: {}", remaining.join(" "));
        return EXIT_ERROR;
    }
    let mut code = EXIT_OK;
    for name in &plan.load {
        let rc = run_modprobe(&module::load_argv(name), dry_run);
        if rc != EXIT_OK {
            code = rc;
        }
    }
    if code == EXIT_OK && plan.load.is_empty() && plan.already.is_empty() {
        if plan.missing.is_empty() {
            eprintln!("tiny-mod-trigger: no hay hardware ni módulos para {}", class.as_str());
        }
        return EXIT_UNAVAILABLE;
    }
    code
}

/// Load or unload one explicit module (used by `tiny-sys mod load|unload
/// <module>`). Exclusions are checked before any `modprobe-ta` invocation.
fn trigger_module(raw: &str, unload: bool, dry_run: bool) -> i32 {
    if let Some(class) = Class::parse(raw) {
        return trigger(class, unload, dry_run);
    }
    let name = module::normalize_name(raw);
    if name.is_empty() {
        eprintln!("tiny-mod-trigger: nombre de módulo vacío");
        return EXIT_USAGE;
    }
    let root = root_dir();
    let exclusions = module::load_exclusions(&root);
    let loaded = loaded_modules();
    if module::is_excluded(&name, &exclusions) {
        eprintln!(
            "tiny-mod-trigger: {name} excluido en /etc/tinyalpine/module-exclusions.conf; \
             no se toca modprobe"
        );
        return EXIT_UNAVAILABLE;
    }
    if unload {
        if !loaded.iter().any(|item| item == &name) {
            println!("no cargado: {name}");
            return EXIT_OK;
        }
        return run_modprobe(&module::unload_argv(&name), dry_run);
    }
    let modules = vec![name.clone()];
    let plan = match module::plan(&modules, &root, &loaded, &exclusions) {
        Ok(plan) => plan,
        Err(PlanError::Excluded(name)) => {
            eprintln!(
                "tiny-mod-trigger: {name} excluido en /etc/tinyalpine/module-exclusions.conf; \
                 no se carga nada"
            );
            return EXIT_UNAVAILABLE;
        }
    };
    for missing in &plan.missing {
        eprintln!("tiny-mod-trigger: {missing} no está en all-modules.sqfs (se omite)");
    }
    if plan.load.is_empty() {
        if !plan.missing.is_empty() {
            return EXIT_UNAVAILABLE;
        }
        println!("ya cargados: {}", plan.already.join(" "));
        return EXIT_OK;
    }
    let mut code = EXIT_OK;
    for name in &plan.load {
        let rc = run_modprobe(&module::load_argv(name), dry_run);
        if rc != EXIT_OK {
            code = rc;
        }
    }
    code
}

fn usage() {
    println!(
        "tiny-mod-trigger — carga bajo demanda de módulos del kernel\n\
         \n\
         USO:\n\
         \x20 tiny-mod-trigger trigger <programa|clase> [--unload] [--dry-run]\n\
         \x20 tiny-mod-trigger plan <clase>\n\
         \x20 tiny-mod-trigger load|unload <módulo> [--dry-run]\n\
         \x20 tiny-mod-trigger list\n\
         \n\
         clases: audio, docker, bluetooth, camera, cifs, nfs\n\
         programas: aplay, mpv, pipewire, pulseaudio, docker, bluetoothctl,\n\
         mount.cifs, mount.nfs, y cualquier binario enlazado a libasound.so\n\
         \n\
         Toda carga pasa por modprobe-ta y respeta\n\
         /etc/tinyalpine/module-exclusions.conf (excluido => código 3).\n\
         Códigos: 0 ok, 1 error, 2 uso, 3 excluido/no disponible."
    );
}

fn dispatch(args: &[String]) -> i32 {
    let Some(command) = args.first().map(String::as_str) else {
        usage();
        return EXIT_USAGE;
    };
    let rest: Vec<&String> = args[1..].iter().collect();
    match command {
        "-h" | "--help" | "help" => {
            usage();
            EXIT_OK
        }
        "list" => {
            for class in [
                Class::Audio,
                Class::Docker,
                Class::Bluetooth,
                Class::Camera,
                Class::Cifs,
                Class::Nfs,
            ] {
                println!(
                    "{:<10} {}",
                    class.as_str(),
                    module::class_modules(class).join(" ")
                );
            }
            EXIT_OK
        }
        "plan" => {
            let Some(token) = rest.first() else {
                eprintln!("tiny-mod-trigger: plan requiere una clase");
                return EXIT_USAGE;
            };
            let Some(class) = Class::parse(token) else {
                eprintln!("tiny-mod-trigger: clase desconocida: {token}");
                return EXIT_USAGE;
            };
            let root = root_dir();
            let modules = modules_for_class(class, &root);
            let exclusions = module::load_exclusions(&root);
            match module::plan(&modules, &root, &loaded_modules(), &exclusions) {
                Ok(plan) => {
                    println!("cargar:  {}", plan.load.join(" "));
                    println!("ya:      {}", plan.already.join(" "));
                    println!("ausentes: {}", plan.missing.join(" "));
                    EXIT_OK
                }
                Err(PlanError::Excluded(name)) => {
                    eprintln!("tiny-mod-trigger: {name} excluido");
                    EXIT_UNAVAILABLE
                }
            }
        }
        "load" | "unload" => {
            let mut dry_run = false;
            let mut target: Option<&String> = None;
            for arg in &rest {
                match arg.as_str() {
                    "--dry-run" | "-n" => dry_run = true,
                    other if other.starts_with('-') => {
                        eprintln!("tiny-mod-trigger: opción desconocida: {other}");
                        return EXIT_USAGE;
                    }
                    _ => {
                        if target.is_some() {
                            eprintln!("tiny-mod-trigger: {command} acepta un solo módulo");
                            return EXIT_USAGE;
                        }
                        target = Some(arg);
                    }
                }
            }
            let Some(target) = target else {
                eprintln!("tiny-mod-trigger: {command} requiere un módulo");
                return EXIT_USAGE;
            };
            trigger_module(target, command == "unload", dry_run)
        }
        "trigger" => {
            let mut unload = false;
            let mut dry_run = false;
            let mut target: Option<&String> = None;
            for arg in &rest {
                match arg.as_str() {
                    "--unload" | "-r" => unload = true,
                    "--dry-run" | "-n" => dry_run = true,
                    other if other.starts_with('-') => {
                        eprintln!("tiny-mod-trigger: opción desconocida: {other}");
                        return EXIT_USAGE;
                    }
                    _ => target = Some(arg),
                }
            }
            let Some(target) = target else {
                eprintln!("tiny-mod-trigger: trigger requiere un programa o clase");
                return EXIT_USAGE;
            };
            match class_for_target(target) {
                Some(class) => trigger(class, unload, dry_run),
                None => {
                    eprintln!("tiny-mod-trigger: {target} no necesita módulos bajo demanda");
                    EXIT_OK
                }
            }
        }
        other => {
            eprintln!("tiny-mod-trigger: subcomando desconocido: {other}");
            EXIT_USAGE
        }
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    std::process::exit(dispatch(&args));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_map_to_classes() {
        assert_eq!(class_for_program("aplay"), Some(Class::Audio));
        assert_eq!(class_for_program("/usr/bin/mpv"), Some(Class::Audio));
        assert_eq!(class_for_program("pipewire"), Some(Class::Audio));
        assert_eq!(class_for_program("docker"), Some(Class::Docker));
        assert_eq!(class_for_program("bluetoothctl"), Some(Class::Bluetooth));
        assert_eq!(class_for_program("mount.cifs"), Some(Class::Cifs));
        assert_eq!(class_for_program("mount.nfs"), Some(Class::Nfs));
        assert_eq!(class_for_program("htop"), None);
    }

    #[test]
    fn audio_hardware_is_detected_from_sysfs() {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("tinyapk-modhw-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("sys/bus/pci/devices/0000:00:1f.3")).unwrap();
        fs::write(base.join("sys/bus/pci/devices/0000:00:1f.3/class"), "0x040300\n").unwrap();
        fs::create_dir_all(base.join("sys/bus/usb/devices/1-1")).unwrap();
        fs::write(base.join("sys/bus/usb/devices/1-1/bInterfaceClass"), "01\n").unwrap();
        assert_eq!(
            audio_driver_modules(&base),
            vec!["snd_hda_intel".to_string(), "snd_usb_audio".to_string()]
        );
        let modules = modules_for_class(Class::Audio, &base);
        assert!(modules.contains(&"snd".to_string()));
        assert!(modules.contains(&"snd_hda_intel".to_string()));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn binary_library_probe_reads_elf_text() {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("tinyapk-modelf-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let path = base.join("fake");
        fs::write(&path, b"\x7fELF...libasound.so.2...libc.so").unwrap();
        assert!(binary_needs_library(&path, "libasound.so"));
        assert!(!binary_needs_library(&path, "libpipewire"));
        assert!(!binary_needs_library(&base.join("missing"), "libasound.so"));
        // A non-well-known binary linked to libasound.so triggers audio.
        let target = path.display().to_string();
        assert_eq!(class_for_target(&target), Some(Class::Audio));
        assert_eq!(class_for_target("htop"), None);
        let plain = base.join("fake-no-sound");
        fs::write(&plain, b"\x7fELF...libc.so").unwrap();
        assert_eq!(
            class_for_target(&plain.display().to_string()),
            None
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn every_load_goes_through_modprobe_ta() {
        assert_eq!(MODPROBE_TA, "modprobe-ta");
        assert_eq!(module::load_argv("snd")[0], MODPROBE_TA);
        assert_eq!(module::unload_argv("snd")[0], MODPROBE_TA);
    }
}
