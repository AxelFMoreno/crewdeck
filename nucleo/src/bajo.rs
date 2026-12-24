//! Operaciones de archivos «bajo una carpeta» relativas a un descriptor (openat2 con RESOLVE_BENEATH y
//! RESOLVE_NO_SYMLINKS, mkdirat, renameat): un agente que escribe en la misma carpeta no puede cambiar un tramo por un
//! enlace entre la comprobación y el uso (segunda auditoría, BAJA de carreras en la papelera y la memoria).

use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;

const O_PATH: u64 = 0o10000000;
const O_DIRECTORY: u64 = 0o200000;
const O_CLOEXEC: u64 = 0o2000000;
const O_NOFOLLOW: i32 = 0o400000;
const RESOLVE_NO_MAGICLINKS: u64 = 0x02;
const RESOLVE_NO_SYMLINKS: u64 = 0x04;
const RESOLVE_BENEATH: u64 = 0x08;
const AT_FDCWD: i32 = -100;

#[cfg(target_arch = "x86_64")]
const SYS_OPENAT2: i64 = 437;
#[cfg(target_arch = "aarch64")]
const SYS_OPENAT2: i64 = 437;
#[cfg(target_arch = "x86_64")]
const SYS_OPENAT: i64 = 257;
#[cfg(target_arch = "aarch64")]
const SYS_OPENAT: i64 = 56;

extern "C" {
    fn syscall(n: i64, ...) -> i64;
    fn mkdirat(dirfd: i32, path: *const std::ffi::c_char, mode: u32) -> i32;
    fn renameat(olddirfd: i32, old: *const std::ffi::c_char, newdirfd: i32, new: *const std::ffi::c_char) -> i32;
    fn unlinkat(dirfd: i32, path: *const std::ffi::c_char, flags: i32) -> i32;
}

#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

fn c(p: &Path) -> std::io::Result<CString> {
    CString::new(p.as_os_str().as_encoded_bytes()).map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))
}

fn openat2(dir: i32, rel: &Path, flags: u64, resolve: u64) -> std::io::Result<OwnedFd> {
    let p = c(rel)?;
    let how = OpenHow { flags: flags | O_CLOEXEC, mode: 0, resolve };
    let fd = unsafe { syscall(SYS_OPENAT2, dir, p.as_ptr(), &how as *const OpenHow, std::mem::size_of::<OpenHow>()) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

/// La carpeta de partida (ruta de confianza: la pone Crewdeck), sin seguir un enlace en su último tramo.
pub fn base(p: &Path) -> std::io::Result<OwnedFd> {
    openat2(AT_FDCWD, p, O_PATH | O_DIRECTORY, RESOLVE_NO_MAGICLINKS).and_then(|f| {
        if std::fs::symlink_metadata(p)?.file_type().is_symlink() {
            return Err(std::io::Error::other("la carpeta es un enlace"));
        }
        Ok(f)
    })
}

/// Una subcarpeta de `dir` (varios tramos), sin salir de ella ni seguir ningún enlace. `crear`: crea lo que falte.
pub fn carpeta(dir: &OwnedFd, rel: &Path, crear: Option<u32>) -> std::io::Result<OwnedFd> {
    let mut actual = openat2(dir.as_raw_fd(), Path::new("."), O_PATH | O_DIRECTORY, RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS)?;
    for t in rel.components() {
        let std::path::Component::Normal(t) = t else {
            if matches!(t, std::path::Component::CurDir) {
                continue;
            }
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
        };
        if let Some(m) = crear {
            let n = c(Path::new(t))?;
            if unsafe { mkdirat(actual.as_raw_fd(), n.as_ptr(), m) } != 0 {
                let e = std::io::Error::last_os_error();
                if e.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(e);
                }
            }
        }
        actual = openat2(actual.as_raw_fd(), Path::new(t), O_PATH | O_DIRECTORY, RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS)?;
    }
    Ok(actual)
}

/// Mueve `de/nombre` a `a/nuevo` (renameat sobre las carpetas ya abiertas).
pub fn mover(de: &OwnedFd, nombre: &str, a: &OwnedFd, nuevo: &str) -> std::io::Result<()> {
    if nombre.contains('/') || nuevo.contains('/') || nombre.is_empty() || nuevo.is_empty() {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    }
    let (n1, n2) = (c(Path::new(nombre))?, c(Path::new(nuevo))?);
    if unsafe { renameat(de.as_raw_fd(), n1.as_ptr(), a.as_raw_fd(), n2.as_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Escribe `nombre` en la carpeta abierta: temporal nuevo (O_EXCL, sin seguir enlaces) y renameat encima.
pub fn escribir(dir: &OwnedFd, nombre: &str, datos: &[u8], modo: u32) -> std::io::Result<()> {
    use std::io::Write;
    if nombre.contains('/') || nombre.is_empty() {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    }
    let tmp = format!(".{nombre}.crewdeck-{:016x}.tmp", rand::random::<u64>());
    let t = c(Path::new(&tmp))?;
    // O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC
    let fd = unsafe { syscall(SYS_OPENAT, dir.as_raw_fd(), t.as_ptr(), 0o1 | 0o100 | 0o200 | O_NOFOLLOW | O_CLOEXEC as i32, modo) } as i32;
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
    let r = f.write_all(datos).and_then(|_| {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(modo))
    });
    drop(f);
    let r = r.and_then(|_| mover(dir, &tmp, dir, nombre));
    if r.is_err() {
        unsafe { unlinkat(dir.as_raw_fd(), t.as_ptr(), 0) };
    }
    r
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn no_sigue_enlaces_ni_sale() {
        let d = std::env::temp_dir().join(format!("crewdeck-prueba-bajo-{}", std::process::id()));
        let fuera = std::env::temp_dir().join(format!("crewdeck-prueba-bajo-fuera-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&fuera);
        std::fs::create_dir_all(d.join("a")).unwrap();
        std::fs::create_dir_all(&fuera).unwrap();
        std::os::unix::fs::symlink(&fuera, d.join("enlace")).unwrap();
        let b = base(&d).unwrap();
        // Un tramo que es un enlace (lo que haría un agente entre la comprobación y el uso): no se sigue.
        assert!(carpeta(&b, Path::new("enlace"), None).is_err());
        assert!(carpeta(&b, Path::new("enlace/x"), Some(0o755)).is_err());
        assert!(carpeta(&b, Path::new("../"), None).is_err());
        assert!(std::fs::read_dir(&fuera).unwrap().next().is_none());
        let x = carpeta(&b, Path::new("a/b/c"), Some(0o755)).unwrap();
        escribir(&x, "nota.md", b"hola", 0o664).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("a/b/c/nota.md")).unwrap(), "hola");
        // El destino ya es un enlace: renameat lo sustituye, no escribe a través de él.
        std::os::unix::fs::symlink(fuera.join("robado"), d.join("a/b/c/otra.md")).unwrap();
        escribir(&x, "otra.md", b"secreto", 0o664).unwrap();
        assert!(!fuera.join("robado").exists());
        let a = carpeta(&b, Path::new("a"), None).unwrap();
        mover(&x, "nota.md", &a, "movida.md").unwrap();
        assert!(d.join("a/movida.md").exists());
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&fuera);
    }
}
